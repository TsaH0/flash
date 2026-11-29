# Stage 13c-2 — Plugin UI

Status: **done** (2026-11-29). Built on the owner's instruction to carry
on without stopping at each gate; this report is for review afterwards.
Branch `stage-13c`. How it was built: DECISIONS 159.

## Commits

| Part | Commit | What |
|---|---|---|
| D3 | `f8b67df` | Toasts, and progress as a toast replaced in place |
| D4 | `6ea6e85` | Status-line segments |
| D5 | `f3d6ac2` | `ed:pick`: the editor's picker over a plugin's items |
| D6 | `6444483` | The pending-key state, the `pending` event, which-key |
| D7 | `384faf1` | Services and events between plugins |
| D10 | the commit carrying this report | The `todo` plugin |

## What was built

- **Toasts** (D3): `ed:toast(text, {ms?, scope?, id?})` returns an ID.
  - It is one line, drawn bottom-right above the status line, newest
    lowest.
  - At most three show; a fourth pushes out the oldest.
  - It expires on the editor's clock (default 3 s, at most 60 s), so a
    replay shows the same.
  - **Progress:** with the `id` of a toast the plugin still shows, that
    toast is replaced and its clock starts again.
  - Scope `ui.toast`. An unload removes them.
- **Status-line segments** (D4): `ed:segment(name, fn(ed, view))`.
  - The text is kept with the (view, revision, mode) it was made for. It
    is made again at the end of an operation, only when one of those
    changed, so cursor moves run no Luau.
  - At most 64 cells and 32 segments. Drawn after the position and
    before the message. When the message needs the room, segments are
    dropped from the right.
- **The plugin picker** (D5): `ed:pick{title?, items}` in a task. It
  opens the editor's picker (its matching, keys and preview pane) and
  returns the chosen item's own table, or nil if the picker closes
  without a choice.
  - `preview` is an item's text, drawn as a document's lines.
  - At most 100,000 items. Not kept for `space '`.
- **Pending keys** (D6):
  - `ed:pending()` returns `{keys, next = {{key, command?, doc?,
    prefix}}}`.
  - **The `pending` event** comes once a sequence has been pending for
    the new `which-key-ms` option (default 500). While shown, it is sent
    again at once as the sequence grows, and `active = false` comes when
    it ends.
  - Nothing is timed while no hook wants the kind.
- **which-key** (bundled, no grants): the continuations in columns in a
  bottom dock sized to its rows. It follows the sequence, closes at its
  end, and never takes the focus.
- **Services and events** (D7):
  - `ed:provide(name, {fn...})` and `ed:service(name)`: calls run as the
    provider, on copies.
  - `ed:emit(name, data)` sends `{kind = "plugin", name =
    "<plugin>:<name>", from, data}` to `ed:on("plugin", {name = ...})`.
  - An unload withdraws the plugin's services.
- **todo** (bundled, `space T`, no grants): TODO, FIXME and NOTE as whole
  words, marked in the lines on screen (`visible` events), and a picker
  of the buffer's that goes to the chosen one.
- **Smaller additions:**
  - `ed:screen()` returns the screen's width and height;
  - `panel_set(P, {size})` resizes a dock in place;
  - `Editor::set_acting` (for the host's service calls);
  - the manifest key `events = ["pending"]`.

## Where it differs from the plan or the spec

- **Segments are drawn before the message, not after it.** The plan
  said "right of the message, before the position". On the flat status
  line the message comes last, after the position, so the segments go
  between the two. The plan's overflow rule is kept: the message keeps
  its room.
- **Service calls copy their arguments and results.** The plan says only
  that calls run as the provider. Without a copy, a function the caller
  passes in (a callback, or a table holding one) would run with the
  provider's grants. A function anywhere in the arguments or results is
  refused; views, buffers and panels pass as handles.
- **Plugin event names are prefixed with the emitter's.**
  `ed:emit("changed")` from git is `git:changed`, so no plugin can emit
  in another's name. *(call)*
- **which-key is lazy on an event, not loaded at startup.** The plan
  loaded it at startup with only its hook. That would build the Luau VM
  in every session. Instead the manifest's `events = ["pending"]` gives
  it a Rust stub hook, which loads it on the first sequence left pending.
  Until then the cost is a Rust deadline per prefix.
- **which-key resizes its dock rather than reopening it.** Closing a
  pane closes a view, and the built-in hook then drops the pending
  sequence (found by its test). Hence `panel_set{size}`.
- **The `pending` and `plugin` kinds are not in `all`.** They are asked
  for by name, as `visible` is.
- **todo's highlights start when it loads** (first `space T`), as git's
  signs do. *(call: the same eager-load question as 13c-1's.)*

## Verification

- `cargo test --workspace --locked --no-fail-fast` (with
  `rust_analyzer_diagnostics_hover_and_definition` skipped: no
  rust-analyzer here): 1,654 passed, 2 failed, 5 ignored. Both failures
  (`save_…_read_only_directory…`) fail at the parent commit too: the
  tests run as root.
- clippy (`-D warnings`) and fmt: clean.
- New tests:
  - **toasts:** expiry and the cap; replace by ID and only by its owner;
    removal with the owner; refused text and duration; the render; Luau;
  - **segments:** made again on a mode change and on edits, not on
    cursor moves; names; the cut; removal; the render and its overflow;
    Luau, with an error reported;
  - **picker:** the chosen index and preview; esc, and a replacing
    picker, answer none once; the title drawn; Luau end to end (the test
    pump now plays the picker worker);
  - **pending keys:** continuations with their commands; the event after
    the wait, on growth and at the end; nothing timed without a hook;
    which-key lazy until the first pending sequence, then shown,
    following `space w`, and closed by esc with the focus kept; the
    manifest key parsed and refused;
  - **services:** the provider acts; the caller's table is untouched;
    functions are refused; a name is its provider's; a call from a task;
    withdrawal. **Events:** delivered by name with their data; another
    name is not delivered; a function in the data is refused;
  - **todo:** the words on screen marked in their scopes, not inside
    longer words; picking one moves the cursor; a word typed later is
    marked after the edit.
- **Not measured:** the standing key-latency benchmark with which-key's
  stub hook subscribed in every session. The stub is Rust, and the added
  per-key work is a comparison of the pending keys at each operation's
  end, but no number backs that.

## Deferred minors

- A service function cannot wait (it is called synchronously, with the
  caller's real handle, not a task handle).
- `ed:emit` data has a depth limit but no size limit beyond the
  operation's 1,024 events.
- todo's picker reads the buffer in 2,000-line batches through `ed:text`
  (1 MiB per call). Very long lines could pass that, and a very large
  buffer could pass the 50 ms command budget.
- which-key lays out at most 12 rows; it does not page.
- Toasts cover the text under them; nothing makes room for them.
