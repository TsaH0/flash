# Out-of-process extensions: a design note

Status: **design only**. Dragon does not expose the extension protocol
below. This proposal describes how a separate process might read documents
and submit revision-checked edits. It is distinct from the existing
language-server client and the [Luau process APIs](plugins.md#programs-stage-13b).

## Why a third tier

Luau plugins run on the main thread, under an interrupt and a memory
limit, and every call they make into the editor is bounded. That fits
behaviour: commands, keymaps, modes and light hooks.

It doesn't fit heavy or untrusted work: a formatter that takes a second, a
linter with its own dependencies, or code the user doesn't want sharing
the editor's memory. That work belongs in another process, where a slow
or crashing extension can't stall a keystroke.

## The boundary

- **Transport.** Propose JSON messages, one per line, over the extension's
  standard input and output. Messages are requests with an `id`, responses
  to an `id`, and notifications. The language-server client is an example
  of off-thread I/O, but uses `Content-Length` framing, not JSON Lines.
- **Who starts it.** The init script would declare the extension (command
  line, working directory). Dragon starts it in its own process group, as
  the runner does for `:compile`, and stops it with
  `SIGTERM` then `SIGKILL` when it unloads or Dragon exits.
- **Ownership.** Each extension gets an owner from `Editor::new_owner`,
  as a Luau plugin does. Everything it registers is under that owner, and
  goes when the process exits, crashes or is stopped. That is
  `Editor::remove_owner`, unchanged.

## Reading

An extension never sees editor internals. It asks for a snapshot:

```json
{"id": 7, "method": "document.read", "params": {"view": "v3", "from": 0, "to": 4096}}
{"id": 7, "result": {"revision": 412, "text": "...", "ranges": [0, 5]}}
```

- Every read is stamped with the **revision** it was taken at. Text is
  bytes in UTF-8 with byte offsets, as in the Luau API, so no offsets are
  converted.
- Reads are bounded as Luau reads are (1 MiB of text, 1,048,576 array
  entries). A large document is read in pieces, each piece with its
  revision.
- Views and documents cross as opaque string IDs (a slotmap key's bits).
  A closed view's ID resolves to nothing, never to a newer view.

## Writing: revision-tagged proposals

A write would work like Luau's `propose`, sent as a message:

```json
{"id": 8, "method": "document.propose",
 "params": {"view": "v3", "revision": 412, "edits": [0, 5, "hello"]}}
{"id": 8, "result": {"revision": 413}}
{"id": 8, "result": {"stale": {"expected": 412, "current": 415}}}
```

- **The editor applies it only if the document is still at `revision`.**
  Otherwise it answers `stale` and changes nothing. The extension re-reads
  and recomputes; nothing is mapped through edits it didn't see. This is
  the same rule Dragon applies to its own language-server results and
  workers that make revision-checked edits.
- An accepted proposal is one transaction: validated (sorted,
  non-overlapping, on character boundaries), one undo step, and one
  `DocumentChanged` event, like any edit.
- A proposal arrives on the main loop like any worker's message. It
  costs one commit, and never runs extension code on the keystroke path.

## Events

An extension subscribes to kinds (`document`, `selection`, `mode`,
`view`), as `ed:on` does. Events are sent as notifications, batched per
frame, carrying revisions. A slow extension doesn't block delivery:
- events queue in its writer up to a bound;
- past that bound, the queue is replaced by one `resync` notification,
  which tells the extension to re-read.

## Budgets without an interrupt

Out of process, nothing needs pre-empting: the extension can't stall the
editor. In place of the interrupt:
- **A reply deadline** for requests the editor makes of the extension
  (for example, a command it registered). Past the deadline the editor
  shows the command as pending, and drops a late reply (the language
  server's rule: late replies to forgotten calls are dropped).
- **A rate bound** on proposals and messages. Past it, the extension's
  messages wait and a status message says so; the input loop never waits.
- **Memory and CPU** are the operating system's to bound (cgroups,
  `rlimit`). Dragon bounds only its own buffers: the queues above.

## What it would reuse

| Need | Existing piece |
|---|---|
| Background I/O pattern | Language-server transport (with different framing) |
| Process start/stop, process groups | Compile runner |
| Ownership and teardown | `new_owner`, `remove_owner`, `acting_as` |
| Stale-safe writes | `Editor::propose` |
| Event batches | The hook registry used by `ed:on` |

What's missing is the protocol's message types, the per-extension owner
bookkeeping in the frontend, and the event queue with its resync bound.
