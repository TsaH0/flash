# Stage 8 — Markers and decorations

Status: **complete; awaiting owner approval.** The independent
fresh-context review ran on 2026-11-18 (owner-authorized; section G.2);
its six findings are fixed on `stage-9`. The implementer's review is
section G.1. Branch `stage-8` (from `main` at the Stage 7c close, with
`main`'s follow-up fixes merged in). Scope: PLAN revision 3, Stage 8.

## A. Status

| Requirement | State |
|---|---|
| Marker semantics: ID, start/end, per-end gravity, collapse or invalidate on deletion, namespace, owner, opaque metadata, bulk clear by namespace or owner | Done (`crate::marker`, `editor/markers.rs`; DECISIONS 055) |
| Phase A: sorted vector updated on every commit; range queries for the viewport | Built, measured, replaced: it broke the commit budget from 10k markers (section F) |
| Benchmark at 1k / 10k / 100k markers in the standing benchmark | Done (`benches/document.rs`, `markers/medium`) |
| Phase B if Phase A breaks the budget: indexed structure with relative offsets, same semantics, tested against an oracle | Done: chunks with per-chunk offsets; checked against a naive model |
| Decorations | Done: markers with a theme scope, drawn by the renderer (DECISIONS 056); `mark`, `mark-clear` |
| Recomputable syntax highlights are not markers | Respected (Stage 9 renders them from a cache) |

## B. Commits (branch `stage-8`)

| Commit | Subtask |
|---|---|
| `b36f066` | 8.1 Marker store (Phase A) mapped on every commit |
| `f5678dd` | 8.2 Markers through the editor: namespaces, scopes, `mark` |
| `1a764c3` | Merge of `main` (the Stage 7c follow-up review fixes, `d8ff6f6`) |
| `39368ac` | Marker IDs resolve only in their own document (follow-up review note) |
| `aaff45b` | 8.3 Decorations drawn by the renderer |
| `0a9738d` | 8.4 Phase B chunked store; marker benchmarks |
| `cc54786` | Clear an owner's markers without removing its registrations |
| `207a592` | 8.5 Report, decisions, status |
| (next) | Decorations queried over the visible bytes only (finding G.7) |

No new dependencies.

## C. Design

### C.1 Semantics (DECISIONS 055)

A marker covers `start..=end` (bytes, both char boundaries,
`start <= end`). Every commit maps every marker of the document before
it returns, through the same change set as the selections:

- each end maps as `ChangeSet::map_pos` with its gravity (`Before`
  stays before text inserted at it, `After` moves past it); text
  inserted strictly inside a marker is inside it;
- if the ends cross (both inside one edit, gravities pointing at each
  other), the end moves to the start;
- `OnDelete::Invalidate` removes a marker when the change deletes all of
  its text: a non-empty marker inside one deleted run, an empty one
  strictly inside one; `Collapse` keeps it, empty;
- undo, redo and history jumps map markers like any commit; undo does
  not bring back removed markers.

`MarkerSpec::new` gives the common defaults: start `After`, end
`Before` (the range does not grow at its edges), collapse, no data, no
decoration. A `MarkerId` carries a process-unique tag of its store, so
an ID from one document never resolves in another.

Through the editor: `register_namespace(name, owner)` (named, owned,
never reused), `add_marker(s)`, `remove_marker`, `clear_namespace`,
`clear_owner_markers`, and `remove_owner` removing the owner's markers
and namespaces with its other registrations. `Effects::markers` asks the
frontend to redraw.

### C.2 Mapping a change (algorithm)

*Problem.* Map up to 100,000 markers per commit, within the commit
budget, for any change set.

*Edit groups.* `ChangeSet::groups_into` lists the change's edit groups
(old offset, bytes deleted, new offset, bytes inserted).
`map_through(groups, pos, assoc)` finds the first group whose closed
range `[old, old + deleted]` holds `pos` by binary search, and applies
the same rule as `map_sorted` (`group_image`): edges of a deletion map
to the replacement's edges, interior positions and pure insertions
follow the gravity. Outside every group, a position shifts by the net
change of the groups before it. A property test checks it equals
`map_pos` for every position and both gravities.

*Phase B store.* Markers sorted by `(start, end, id)` are cut into chunks
(split above 512, rebuilt at 256). A chunk stores positions relative to
its `delta`. For each chunk, the span from its first start to its
largest end is compared with the groups (one binary search). If no
group's closed range meets the span, every position in the chunk lies
strictly between the same two groups, where the change is a pure shift:
the chunk adds the shift to `delta`, O(1). Otherwise the chunk is
normalised and each marker mapped as above, invalidated ones removed,
and the chunk re-sorted if gravity reordered it. Boundaries next to a
remapped chunk are then checked; if a marker now sorts past its
neighbour chunk, all chunks are rebuilt (only possible with mixed
gravities inside one edit).

*Why it is correct.* Uniform chunks: for `p` strictly between group
`g_{i-1}`'s range and group `g_i`'s, `map_pos(p) = p + net(g_0..g_{i-1})`,
the same for every `p` there and independent of gravity. Remapped
chunks use the per-position rule, equal to `map_pos` by test. Order:
mapping is monotone for one gravity; ties broken by gravity can reorder
only positions inside one group, which lie in remapped chunks, and those
are re-sorted and their boundaries checked.

*Complexity.* A commit costs O(chunks · log groups + markers in touched
chunks · log groups). Typing touches one or two chunks: about
`n / 256 + 512` steps. A change with groups everywhere (10,000 cursors)
touches every chunk: O(n log groups), as Phase A. Queries walk chunk
headers to the end of the range and scan the chunks that touch it.

*Corner cases.* Empty markers at an insertion; markers at the text's
end; a replacement covering a marker exactly; an empty marker at the
edge of a deletion (kept) versus strictly inside (invalidated); markers
whose gravity carries them across a chunk boundary.

*Rejected.* Phase A (below); a full relative-offset B-tree (more code
for the same typing bound); one interval tree over absolute positions
(every commit rewrites it).

### C.3 Decorations (DECISIONS 056)

The renderer asks each drawn line (or run of wrapped rows) for its
document's markers over the span it draws, keeps the decorated
non-empty ones with their scope's theme style, and patches each
grapheme's style: text, then decorations in order of start, then the
search highlight, then selection and cursor. Scope names are interned by
the editor; styles are looked up each frame, so a theme reload applies
at once. The renderer's reused buffers moved into one `Scratch` struct.

## D. Tests

New in Stage 8: 11 hand-written marker cases; 3 marker property tests
(one change against the model with chunks of 2–8; the query path at
sizes up to 400 with chunks from 2 to 512; a multi-step sequence of
adds, removals, edits and queries); the `map_through` property test; one
document test (commits, undo, redo, jumps); 8 editor tests (namespaces,
owners, scopes, `mark`, cross-document IDs, clear by owner); 4 renderer
tests; 1 pty test (`:mark`). Phase A's logic and Phase B's were each
checked by five mutants (no invalidation, no end clamp, a strict prune,
no re-sort, no `last` carry; and an off-by-one in the touch test, no
reindex of touched chunks, no order rebuild, no reindex after a split,
the uniform shift dropped): every mutant failed at least one test.

Workspace: 483 passed, 0 failed, 2 ignored.

## E. Commands run

On the final tree (`stage-8`):

- `cargo fmt --all -- --check`: clean.
- `cargo clippy --offline --workspace --all-targets --all-features -- -D warnings`: clean.
- `cargo test --offline --workspace --no-fail-fast`: 483 passed, 0 failed, 2 ignored (the pty measurements).
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --features small-chunks --lib`: 396 of 396 (369 s; built at `0a9738d`, before the clear-by-owner test).
- `PROPTEST_CASES=4096 cargo test --offline --release -p flash-core --lib`: 397 of 397 (108 s; the final tree).
- `cargo bench --offline -p flash-core --bench document -- markers` (Phase A
  then Phase B, same day; one rerun of the noisy 0/100k cases).
- `cargo bench --offline -p flash --bench editor` with `FLASH_BENCH_JSON`.

## F. Benchmarks

Same machine, release, Criterion means (the standing benchmark), 1 MB
`medium` fixture, one view:

| markers | commit, one cursor: A → B | undo: A → B | 60-line query (B) |
|---|---|---|---|
| 0 | 3.1 → 3.0 µs | 2.0 → 2.1 µs | 3.5 ns |
| 1k | 11.7 → 6.2 µs | 10.9 → 5.5 µs | 0.20 µs |
| 10k | 104 → 8.8 µs | 114 → 7.7 µs | 0.18 µs |
| 100k | 1,717 → 26.9 µs | 3,815 → 27.8 µs | 0.75 µs |

A 10,000-cursor commit: 5.9 ms without markers, 14.6 ms with 100k (both
phases; every chunk is touched). One noisy run gave 0-marker commits of
6 µs and 10k-cursor commits of 20 ms; the rerun is quoted.

End to end (editor bench, key pattern, key plus frame, 80×24, decorated
markers, ns): 0 markers p50 113,193 / p99 271,717; 1k 123,761 /
267,348; 10k 125,580 / 278,951; 100k 150,680 / 296,042
(`bench/results/stage-8-editor.jsonl`). Section 4 targets: the commit
stays well under 100 µs at 100k markers; event to flush stays under
2 ms p99.

## G. Review

### G.1 Implementer's review of the full Stage 8 diff

| # | Severity | Finding | Resolution |
|---|---|---|---|
| 1 | Major | Phase A broke the commit budget from 10k markers. | Phase B (DECISIONS 055). |
| 2 | Major | `MarkerId` was documented as session-unique while each store had its own slot map (found by the 7c follow-up review). | Store tags in IDs; cross-document test. |
| 3 | Minor | Clearing by owner was only possible through `remove_owner`. | `clear_owner_markers`. |
| 4 | Minor | Phase B's first draft reindexed every chunk with a zero offset after an edit (O(n) when typing near the end). | Only touched chunks; a per-chunk flag for the boundary check. |
| 5 | Note | Chunks are never merged; queries walk chunk headers from the start. | Accepted, bounded (DECISIONS 055 trade-off). |
| 6 | Note | No event when a marker is invalidated; plugins see it gone on lookup. | Deferred to Stage 11 (plugin API). |
| 7 | Major | Without soft wrap, each drawn line collected every decorated marker from its drawing start to the line's end, not only the visible ones: 20,000 per frame on a 200 KB line with a marker every 10 bytes (found after the stage closed, before Stage 9). | The query covers the visible bytes (`highlight::bytes_of`, as search does); `Renderer::decorations` counts them; test `decoration_work_is_bounded_by_the_visible_text`. |

### G.2 Independent review (2026-11-18)

A fresh-context reviewer given this document and the code, asked for
failing tests around marker ranges and cleanup across edits. It ran the
store against a naive per-marker model on 63,000 random cases (no
failure) and committed six failing tests, all Minor (`c3d4cf9` on
`stage-9`). Fixes in `777774e` (DECISIONS 055, amended):

| # | Finding | Resolution |
|---|---|---|
| F1 | A history jump mapped markers through one composed change set: a marker could land elsewhere than undoing each step puts it, or be invalidated where the steps keep it. | Jumps map markers through each step in order. `review_goto_maps_markers_as_undoing_each_step_does`, `review_goto_invalidates_markers_as_undoing_each_step_does`. |
| F2 | A `Collapse` marker whose whole text was replaced covered the new text instead of being empty. | Empty at its start's image (store and model). `review_a_collapse_marker_replaced_exactly_is_empty`. |
| F3 | A cloned store kept its tag, so new markers in the copy and the original shared IDs. | A clone takes a new tag (IDs from the original do not resolve in the copy). `review_markers_added_after_a_clone_have_distinct_ids`. |
| F4 | `mark-clear` cleared any namespace called `mark`, another owner's included; `mark` failed if a plugin took the name. | The built-ins register `mark` at startup; `mark-clear` checks the owner. `review_mark_clear_leaves_another_owners_mark_namespace_alone` (adapted: the plugin can no longer take the name). |
| F5 | A decoration starting inside a grapheme cluster (on a combining mark) was not drawn. | A grapheme takes every decoration overlapping its bytes. `review_a_decoration_starting_inside_a_cluster_is_drawn`. |
| Note | With soft wrap, each grapheme scans the decorations on its line that start before it (bounded by the screen, not linear). | Deferred. |

Not a defect by the reviewer's reading, noted: `remove_owner` removes
other owners' markers inside the removed owner's namespaces (documented).

## H. Known limitations

- Undo does not restore removed markers or earlier ranges.
- No marker-invalidation event yet.
- Many-cursor edits with many markers cost O(markers).
- Decorations are styles over text ranges only (no virtual text, no
  gutter signs).
- The Stage 7c known limitations stand (stage-7c.md H).

## I. Questions for the reviewer

- Is undo restoring markers wanted (it needs marker state in history)?
- Should `mark` markers be per view rather than per document?

## J. Next stage

Stage 9: background services, Tree-sitter, highlighting (PLAN).
