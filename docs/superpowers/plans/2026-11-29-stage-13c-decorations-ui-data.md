# Stage 13c — Decorations, plugin UI, editor data: Design and Plan

> The owner asked on 2026-11-29 for the work to continue through the
> stages without stopping at each gate ("continue"), after 13b's report
> said 13c's design was still an outline (spec §15). This document is
> that design, written without the owner's review. Each choice marked
> *(call)* is one the owner may want to revisit. Each half ends in a
> stage report and a DECISIONS entry.

**Spec:** `docs/superpowers/specs/2026-11-29-plugin-platform-design.md`
§15 (outline).

**What it serves** (the spec's Neovim table):
- gitsigns (signs);
- lualine (status segments);
- which-key (the pending-key state);
- fidget and noice (toasts, progress);
- trouble and todo-comments (diagnostics reads, a plugin picker);
- indent guides (visible-range decorations, virtual text);
- composition between plugins (services, events).

DECISIONS continue at **158**.

## Global constraints (as 13a and 13b)

- No Luau on the per-key path of ordinary typing.
- A decoration costs the renderer only the rows it is on.
- Every new registration is owned and removed with its owner.
- The flat one-row status line stays one row.

## Design

### D1. Decorations are markers with more to draw

A marker gains, besides its range's `decoration` scope:
- **a sign:** one character and a scope, drawn in a **sign column** left
  of the line numbers;
- **a line scope:** the whole row of its start line drawn in that
  scope's background;
- **end-of-line virtual text:** a short string and a scope, drawn after
  the line's last character when there is room, never wrapped, never
  part of the text.

They map through edits as markers do, so a sign follows its line.

- **The sign column** is two cells wide. The `sign-column` option
  (`auto` | `yes` | `no`, default `auto` *(call)*) controls it; `auto`
  shows it while the document has a marker with a sign. The marker
  store counts its sign markers, so the check is O(1).
- **Inline and overlay virtual text are not in 13c** *(call)*. They
  change the layout (wrapping, cursor columns), so they come with a
  layout pass of their own.
- **New UI scopes:** `ui.sign.added`, `ui.sign.changed`,
  `ui.sign.removed`, `ui.sign.error`, `ui.sign.warning`,
  `ui.virtual-text`, `ui.line.highlight`.

**Luau:** `ed:decorate(v, {{line, sign?, sign_scope?, line_scope?,
text?, text_scope?}, ...})` returns a count. The markers sit in the
plugin's namespace; `ed:unmark(v)` removes them with its other markers.

### D2. Visible-range events, not provider callbacks *(call)*

The spec's "visible-range providers" are a new event kind, `visible`:
`{view, first, last}`. It is sent when a view's first or last line, or
its document's revision, changed since the last time it was sent for
that view, at most once per event per view.

A plugin's hook, filtered by pane or buffer, then decorates those
lines. That is the same thing as a provider callback, delivered through
the existing hook machinery: frozen tables, filters in Rust, budgets.

### D3. Toasts and progress

- `ed:toast(text, {ms?, scope?})` shows an ephemeral message, drawn
  bottom-right above the status line, at most three at once (the oldest
  goes). It expires on the editor's clock (default 3 s), so a replay
  shows the same.
- **Progress** is a toast updated in place: `ed:toast` returns an ID, and
  `ed:toast(text, {id = id})` replaces it.

### D4. Status-line segments

`ed:segment(name, fn(ed, view) -> text)` adds a segment, drawn right of
the message, before the position.
- Its text is cached per (view, revision, mode) and recomputed only when
  one of those changes: never once per key while nothing changes.
- At most 64 cells per segment *(call)*.
- On overflow, the message keeps its room and segments are dropped from
  the right.

### D5. A plugin picker

`ed:pick{title, items = {{text, value?, preview?}, ...}}` in a task
waits for the user's choice in the existing picker (matching, keys) and
returns the item, or nil.
- `preview` is a string, shown as the picker's preview.
- At most 100,000 items.

### D6. The pending-key state

- `ed:pending()` returns the keys typed so far of an unfinished
  sequence, and the continuations: `{keys, next = {{key, command,
  doc}}}`.
- Event kind `pending`, sent when a prefix has been pending for the
  `which-key-ms` option (default 500 ms) *(call)*.
- A bundled `which-key` shows the continuations in a float. It is lazy,
  with no grants, and loads on the first `pending` event. Since nothing
  else could trigger that load, it is loaded at startup but registers
  only its hook *(call)*.

### D7. Services and events between plugins

- `ed:provide(name, table)` publishes a frozen table of functions under
  `name`.
- `ed:service(name)` returns it, or nil. The table is the provider's;
  calls run as the provider.
- `ed:emit(name, data)` sends `{kind = "plugin", name, data}` to hooks
  subscribed with `ed:on("plugin", {name = "git:changed"}, fn)`. `data`
  is copied through the JSON value model, so no table is shared
  *(call)*.
- An unload withdraws its services.

### D8. Editor data (reads, bounded)

- `ed:diagnostics(v)` returns `{{line, col, end_line, end_col,
  severity, message, source}}`, at most 10,000.
- `ed:symbols(v)` returns document symbols, through a language-server
  call in a task.
- `ed:syntax_node(v, offset)` returns `{kind, start, end, parent?}`, if
  the document has a tree.
- `ed:lsp_request(v, method, params)` makes a custom language-server
  request, in a task: the result, as JSON values.

### D9. Marker flags `invisible` and `read_only`

- `read_only`: a commit that touches the range is refused, with a
  message. Use: headers in a commit buffer, REPL prompts.
- `invisible`: the layout skips the range (folding, concealment). This
  needs the layout to skip bytes. It is designed in 13c-3 and may move
  to the performance stage if it costs the layout's hot path *(call)*.

### D10. Bundled plugins on these

- git gains **signs** (D1, D2): `git diff -U0` per file on open, save and
  a pause after edits.
- **`todo`**: TODO, FIXME and NOTE highlights in visible lines (D1, D2),
  and a picker of them in the buffer (D5).
- **`which-key`** (D6).

## Gates

- **13c-1, decorations:** D1, D2, git signs. Branch `stage-13c`.
- **13c-2, plugin UI:** D3–D7, `which-key`, `todo`.
- **13c-3, data and markers:** D8, D9.

## Part 13c-1

### Task 1: signs, line scopes and end-of-line text

- **Core:**
  - `marker::Sign { ch: char, scope: ScopeId }`;
  - `MarkerSpec { sign, line_scope }` and the same fields on `Marker`;
  - `Markers::set_virtual_text(id, VirtualText { text, scope })`, stored
    beside the entry and dropped with it;
  - `Markers::signs()`, a count;
  - the `sign-column` option (index 22);
  - `Gutter` gains its sign column (`Geometry::signs`).
- **Renderer:** the sign column, line backgrounds, and end-of-line text,
  for the rows drawn only.
- **Luau:** `ed:decorate`.
- **Tests:**
  - signs follow their line through edits;
  - the count stays right through removal and invalidation;
  - `auto` shows the column only with signs;
  - the text width shrinks by two;
  - render tests for the sign cell, the line background, the virtual
    text, and the text cut at the edge.

### Task 2: `visible` events

- `EditorEvent::Visible { view, first, last }`, kind `VISIBLE`. It is
  computed after each event for every view on screen and sent only when
  the view's (first, last, revision) changed.
- **Tests:**
  - a scroll sends one;
  - a key that moves the cursor inside the screen sends none;
  - an edit sends one;
  - a filter by pane;
  - the cost: no event for views nobody subscribed to (no table built).

### Task 3: git signs

- In the git plugin: on `buffer-opened`, `saved`, and 300 ms after the
  last document change (a timer), it runs `git diff -U0 --no-color --
  <file>`. It parses the hunks into added, changed and removed lines and
  decorates them (`+`, `~`, `_`).
- **Tests:** a repository file changed in each way, with signs on the
  right lines; a file outside the repository gets no signs and no error.

**Then:** the 13c-1 report and DECISIONS 158.
