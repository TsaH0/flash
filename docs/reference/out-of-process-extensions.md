# Out-of-process extensions: a design note

Status: **design only** (PLAN Stage 12, DECISIONS 148). Nothing here is
built. It describes how an extension in another process (PLAN §2.10's
third tier, "WASM or separate process") would edit Dragon's documents with
the same guarantees as an in-process Luau plugin.

## Why a third tier

Luau plugins run on the main thread, under an interrupt and a memory
limit, and every call they make into the editor is bounded. That fits
behaviour: commands, keymaps, modes and light hooks.

It doesn't fit heavy or untrusted work: a formatter that takes a second, a
linter with its own dependencies, or code the user doesn't want sharing
the editor's memory. That work belongs in another process, where a slow
or crashing extension can't stall a keystroke.

## The boundary

- **Transport.** JSON messages, one per line, over the extension's
  standard input and output. This is the framing the language-server
  client already uses (Stage 10), so the same worker thread and
  reader/writer code serve it. Messages are requests with an `id`,
  responses to an `id`, and notifications.
- **Who starts it.** The init script would declare the extension (command
  line, working directory). Dragon starts it in its own process group, as
  the runner does for `:compile` (Stage 11c-1), and stops it with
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
  A closed view's ID resolves to nothing, never to a newer view
  (DECISIONS 123).

## Writing: revision-tagged proposals

A write is the Luau `propose` (DECISIONS 125), sent as a message:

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
  workers: a stale async result is never applied (§2.11's invariants).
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
  server's rule, Stage 10: late replies to forgotten calls are dropped).
- **A rate bound** on proposals and messages. Past it, the extension's
  messages wait and a status message says so; the input loop never waits.
- **Memory and CPU** are the operating system's to bound (cgroups,
  `rlimit`). Dragon bounds only its own buffers: the queues above.

## What it would reuse

| Need | Existing piece |
|---|---|
| Framing, a reader/writer thread | Stage 10's language-server transport |
| Process start/stop, process groups | Stage 11c-1's runner |
| Ownership and teardown | `new_owner`, `remove_owner`, `acting_as` (DECISIONS 122, 127) |
| Stale-safe writes | `Editor::propose` (DECISIONS 125) |
| Event batches | the hook registry (Stage 7), as `ed:on` uses it |

What's missing is the protocol's message types, the per-extension owner
bookkeeping in the frontend, and the event queue with its resync bound.
