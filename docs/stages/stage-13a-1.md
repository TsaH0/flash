# Stage 13a-1 — The plugin primitives: interrupt, filtered hooks, scratch buffers, local keys, panels

Status: **done, awaiting the owner's approval** (2026-11-29). 13a-2 (I/O
and the explorer, Tasks 4–7, branch `stage-13a-2`) starts only after it.
Branch `stage-13a-1`, local commits, nothing pushed.

- Plan: `docs/superpowers/plans/2026-11-29-stage-13a-plugin-core-and-explorer.md`
  (`715916e`). Spec: `docs/superpowers/specs/2026-11-29-plugin-platform-design.md`.
- Executed inline (superpowers:executing-plans). The ledger, with every
  ruling, is
  `.superpowers/sdd/2026-11-29-stage-13a-plugin-core-and-explorer/progress.md`
  (git-ignored); raw bench output is beside it.
- How it was built: DECISIONS 154.

## Commits

| Task | Commit | What |
|---|---|---|
| T1 | `a99a1be` | A sampled interrupt, hooks filtered in Rust, one frozen event table per round |
| T2 | `4ee4ff3` | Scratch buffers; buffer- and pane-local key layers |
| T3 | `69b8b3b` | Panels: float groups in one frame and docks, laid out in Rust; `cursor-line` |
| Review | `45abce7` | At most 16 panes, counted before the table is read |

## What 13a-1 built

- **Interrupt** (T1): the plugin interrupt reads the clock every 256
  safepoints instead of at each, and checks at once on every entry.
- **Filtered hooks** (T1): `ed:on(kinds, {buffer?, pane?, mode?, language?}, fn)`.
  The filter is matched in Rust at delivery. A hook is not called for a
  batch with nothing it matches, and it gets only the events it matches.
  The event tables of one delivery round are built once, frozen
  (`table.freeze`) and shared by every hook given the same events.
- **Scratch buffers** (T2): `Editor::open_scratch` makes a pathless
  document that an owner holds, named where a path shows. It can be
  read-only to the user and listed in the buffer picker or not.
  `replace_scratch_text` is one change outside undo, for its owner only.
  The owner's removal closes it. Luau: `ed:buffer{...}`, `ed:set_text`,
  `ed:buffer_of(view)`.
- **Local key layers** (T2): `Editor::bind_local(owner, Doc|View, mode, binds)`.
  Precedence: a pane's layers, then its buffer's, then the global ones.
  The merged tries are built per (pane, buffer, mode) on first use and
  dropped on any change. A sequence pending in one pane does not continue
  in another. Layers go with their target and owner, and follow a command
  stack's moved bottom. Luau: `ed:bind_local(buffer_or_view, mode, keys)`.
- **Panels** (T3):
  - `PanelSpec` is a float with `collapse_below`, or a dock at the
    bottom, left or right with a size. Each pane is a document with an
    optional width (cells or `"n%"`), and one pane can be marked primary.
  - Layout is pure (`layout_float`, `layout_docks`), so a resize needs
    no Luau. A float's frame is the text area less 2 columns on each side
    and 1 row above and below. Below `collapse_below` only the primary
    pane shows, and nothing shows under 3×3. Docks are carved from the
    tiles' area.
  - Each pane is an ordinary view and never a tile. A panel that takes
    the focus remembers where it came from (recorded in `focus_to`,
    however the focus moved) and gives it back on close.
  - `cursor-line` (option 21, off by default) and the theme scopes
    `ui.panel.border`, `ui.panel.title`, `ui.panel.footer` and
    `ui.cursor-line`.
  - `flash-term` draws docks after the tiles and floats over them. A
    float's frame is cleared to `ui.popup`, with rounded corners, the
    title and header in the top border, the footer in the bottom one,
    and hairlines with `┬`/`┴` junctions.
  - Luau: `ed:panel{...}` returns a `Panel`, used with `ed:panel_pane`,
    `ed:panel_set`, `ed:panel_focus` and `ed:panel_close`.

## Where it differs from the plan

- **The Luau panel and buffer calls are methods on `ed`**, not on
  `Panel` or `View` (`ed:panel_pane(P, i)`, not `P:pane(i)`; likewise
  `ed:buffer_of(view)`, not `view:buffer()`). The handles hold only an ID
  and cannot reach the editor. Same pattern as `Buffer` and `View` today.
- **The interrupt's 1.5× target (spec §8) is not met.** On a
  100k-step tight loop the interrupt costs 2.22× a plain VM at p50, down
  from 5.3× (12b M3). An mlua interrupt callback that does nothing costs
  2.07× on its own (bench group "mlua's floor"), so sampling is within 7%
  of what mlua's safe API allows. Going lower needs `unsafe` Luau
  callbacks, which `#![forbid(unsafe_code)]` rules out, or a change to
  mlua.
- The proptests are in `panels_tests.rs`, not a separate
  `panels_proptests.rs`. Scratch ownership lives in an editor-side map,
  and the name in the existing `Document::name`, not in a new field on
  `Document`.
- **Added beyond the plan** (from the self-review, each with a test that
  failed first):
  - From a panel's pane, opening a document replaces (or splits beside)
    *the tile the panel took the focus from*. Before, it replaced the
    first tile, and a split-open fell back to `set_only`, which dropped
    every other tile. A compile output opened from a pane goes below
    that tile too.
  - `split`, `vsplit` and `only` do nothing while a pane has the focus.
    `only` used to put the pane's view into the tile tree, where it was
    a tile and a pane at once. `split` used to make a focused view that
    was on no tile.
  - Closing a pane's view (not the panel) gives the focus back to where
    the panel took it from.
  - At most 16 panes per panel (`MAX_PANES`). The Luau side counts the
    table before reading it. Titles, headers and footers are held to the
    1 MiB text rule.

## Review Focus item 3: a tiny terminal

Resizing to 10×3 with a float open hides the float and keeps the focus.
Resizing back to 80×24 shows it again, collapsed to its primary pane
(80 < 85 columns): `a_tiny_screen_hides_a_float_without_panicking`. The
layout proptests cover widths 1–299, heights 1–99 and 1–4 panes of
random sizes. A float is either `None`, or its panes and hairlines cover
the inner width exactly, disjoint and in order.

## Measurements

Release build, this machine, `cargo bench -p flash --bench editor`, ns
per event (the key pattern, edit plus render into a sink, cells
strategy). The before column is T1's head (`a99a1be`); the after column
is T3's.

| Case | before p50 / p99 | after p50 / p99 |
|---|---|---|
| small 80×24 | 47,001 / 75,870 | 46,150 / 74,651 |
| medium 80×24 | 64,563 / 155,587 | 63,644 / 149,316 |
| medium 200×60 | 199,633 / 281,863 | 190,194 / 273,784 |
| unicode 80×24 | 66,487 / 169,367 | 66,005 / 167,160 |
| medium, 100,000 markers | 94,800 / 178,589 | 93,598 / 176,701 |
| medium 120×40, no panel | — | 102,765 / 189,770 |
| medium 120×40, a float of three panes open | — | 206,291 / 298,281 |

- With no local layers and no panels, a typed key costs what it did
  (within noise). This meets the plan's "no Luau on the per-key path"
  rule and T2's acceptance.
- **An open float doubles the per-event time** (+100 µs at p50 on 120×40)
  because the tile is still composed in full under the frame before the
  float is drawn over it. That is still well inside PLAN §4's 2 ms p99
  from dequeue to flush. Skipping the covered cells is a deferred minor.
- Interrupt (T1, `cargo bench -p flash-plugin --bench vm`): see above,
  2.22× a plain VM on a tight loop, against mlua's floor of 2.07×.

## Verification

- `cargo test --workspace --offline --locked`: 1,547 passed, 0 failed,
  4 ignored.
- `cargo clippy --workspace --all-targets --offline --locked -- -D warnings`:
  clean. `cargo fmt --all -- --check`: clean.
- Not verified: drawing in a real terminal (the render tests check the
  grid only), and the pty benchmark (no plugin uses panels yet).

## Review

A self-review of the branch, as the owner asked (no paid agent); it is
weaker than a fresh reviewer. It found the two tile-tree bugs and the
missing pane limit above, all fixed with tests.

## Deferred minors

- The tile under an opaque float is composed and then covered (above).
- A hidden float (too small to show) keeps the focus, so keys go to a
  pane that is not on screen until the terminal grows. This is by plan
  ("focus is kept"), but nothing on screen says so.
- `next-view`/`previous-view` cycle through every view, panel panes
  included (and hidden views, as before 13a).
- A merged local trie for a closed view whose buffer has local layers
  stays cached until the next keymap change. It is bounded by the number
  of views ever opened between changes.
- A dock's footer is not drawn (the spec puts footers in a float's
  bottom border only).
- No mouse support exists, so clicks on a float are not an issue yet.
  When mouse support lands, hit-testing must put floats above tiles.
