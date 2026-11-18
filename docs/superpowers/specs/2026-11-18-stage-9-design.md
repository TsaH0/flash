# Stage 9 design — background services, Tree-sitter, highlighting

Date: 2026-11-18. Approved by the owner in conversation (2026-11-18).
Scope: PLAN revision 3, Stage 9.

## Intent

Source code is highlighted while typing stays within the latency budget
(PLAN section 4: core commit well under 100 µs p99, event to flush under
2 ms p99). Parsing and highlight queries never run on the main thread.
Stale results are never applied as if they were current.

## Goals

- A worker service: one bounded, latest-wins request slot per document,
  results tagged with the revision they were computed against, the main
  loop dropping results older than what it already applied.
- Tree-sitter, statically linked grammars: Rust, TOML, JSON, C, Python.
  Language detected by extension and first line.
- `InputEdit`s computed on the main thread at commit time; incremental
  reparse in the worker from rope chunks (`Text::chunk_at_byte`) reusing
  the old tree; a cancellation flag.
- Highlights for the visible range plus a margin, queried in the worker,
  returned as flat style spans; the main thread maps cached spans
  through each commit (provisional until the next result) and the
  renderer only reads them.
- Stress: continuous editing while `large` reparses; several revisions
  landing before one parse finishes; saturated slot. The p99 edit latency
  during background parsing is recorded.

## Non-goals

- Markdown (two grammars with injections), injections in general, locals
  queries, indentation, text objects from the tree, folding.
- Highlights as markers (PLAN Stage 8: recomputable highlights are render
  cache).
- Language configuration from TOML (`[languages]`). The detection table is
  registered data (below), so a later stage can load it from config.

## Anti-goals

- Any Tree-sitter call (parse or query) on the main thread, at render
  time or otherwise.
- A per-key cost that grows with document size: no full-document mapping
  of spans, no unbounded edit queue.
- C dependencies in `flash-core` (it keeps `#![forbid(unsafe_code)]` and
  stays pure Rust).

## Constraints

- MSRV 1.85 for building (DECISIONS 053). tree-sitter 0.26.8 (1.77) and
  tree-sitter-language 0.1.7 (1.77) are pinned exactly; newer releases
  need 1.90. Grammar crates: tree-sitter-rust 0.24.2, tree-sitter-toml-ng
  0.7.0, tree-sitter-json 0.24.8, tree-sitter-c 0.24.2,
  tree-sitter-python 0.25.0, streaming-iterator 0.1.9. All are in the
  local cache and resolve offline (checked 2026-11-18 with a throwaway
  crate: builds, parses, queries). Transitive `cc` 1.11.x, `regex` 1.13
  declare 1.65.
- A C compiler is needed to build (grammars are C). Present here.
- Measured in the spike (release): Rust highlight query compile 25 ms;
  full parse of 1 MB of Rust 139 ms; query over a 4 KB window 0.5 ms
  (1,440 captures).

## Approaches

1. **New crate `flash-syntax` (chosen).** Tree-sitter, grammars, the
   worker thread. `flash-core` gains only plain data: edit points per
   commit, the job and result types, and a span cache per document.
   Keeps C and FFI out of core (PLAN 2.2 allows a crate for a concrete
   reason).
2. Tree-sitter inside `flash-core`. Simplest wiring, but core would
   depend on C grammars and every core test would build them.
3. `tree-sitter-highlight` for queries. Rejected: it needs the whole
   source as one contiguous `&[u8]`, so every query would copy the
   document out of the rope. A `QueryCursor` with a closure
   `TextProvider` over rope chunks and `set_byte_range` does the same
   work without the copy.

## Design

### Core data (`flash-core`)

- **Languages registry** on the `Editor`: `register_language(LanguageInfo
  { name, extensions, first_line_prefixes }, owner)` → `LanguageId`.
  `flash-syntax` provides the five defaults; the app registers them at
  startup. Detection on document creation (load, open, new with a path):
  extension first, then first-line prefixes (`#!/usr/bin/env python`,
  `#!/usr/bin/python`). Document option `language` (string, empty =
  detect) and global option `syntax` (bool, default true) per PLAN 2.11.
- **Edit points at commit.** When a document has a language,
  `Document::commit` records, per edit group in order, a `SyntaxEdit`
  (start, old end, new end as bytes and `(row, column-in-bytes)` points),
  in the coordinates Tree-sitter applies them in: group *i* starts at its
  new offset (groups before it already applied). Deleted text's newlines
  are counted from the old text before apply; new points from the new
  text after. O(groups · log n), nothing without a language. Pending
  edits since the last submitted job are kept on the document with the
  revision they start from; above 4,096 they are replaced by "reset"
  (the worker reparses from scratch).
- **Span cache** per document: sorted, non-overlapping `(start, end,
  ScopeId)` spans, the byte ranges they cover, the revision they were
  computed at, and the revision they are mapped to. Each commit maps
  them through the change set (`map_through`; start `After`, end
  `Before`, empty spans dropped), O(spans · log groups); spans are
  bounded by the requested windows (below), so this is bounded per
  commit regardless of document size. Spans in an edited group are kept
  (provisional) until the next result.
- **Requests.** After each batch of events the editor computes, per
  document with a language and `syntax` on, the windows its views need:
  for each view, the visible lines plus one screen above and below,
  clamped to 32 KiB before and 64 KiB after the first visible byte (a
  1 MB line does not request 1 MB). If the revision or the windows are
  not covered by what was last requested, it emits
  `Request::Syntax(SyntaxJob { doc, revision, base, edits, text, language,
  windows })` with an O(1) text snapshot. Closing a document emits
  `Request::SyntaxClose(doc)`.
- **Results.** `Editor::syntax_done(SyntaxDone { doc, revision, windows,
  spans, captures })`: dropped if the document is gone, if
  `revision <=` the cache's computed revision, or if `revision` has left
  the revision log; otherwise the spans are mapped forward through the
  log (`map_from`) to the current revision and installed. Capture names
  come with the result (`Arc<[String]>`); the editor maps capture *i*
  to a `ScopeId` for `syntax.<capture>` once per language.
- **Scope styles** are resolved into a `Vec<Style>` indexed by
  `ScopeId` when the theme or the scope list changes, with prefix
  fallback (`syntax.function.method` → `syntax.function` → plain). The
  renderer reads a field per span; decorations use the same table.
- **Default theme**: `syntax.keyword`, `syntax.string`, `syntax.comment`,
  `syntax.function`, `syntax.type`, `syntax.constant`, `syntax.number`,
  `syntax.property`, `syntax.operator`, `syntax.punctuation`, and so on,
  in the default config's `[theme]` with ANSI colors.

### Worker (`flash-syntax`)

- One thread. A slot map `DocumentId → job`; a new job for a document
  replaces an unstarted one and **concatenates** its edits after the
  replaced job's (the replaced job's `base` is kept), so the worker's
  tree never misses an edit. Bounded by the number of documents.
- Per document the worker keeps `(Tree, revision, language)`. A job whose
  `base` is not the tree's revision, or a reset, or a language change,
  parses from scratch. Otherwise it applies the edits (`Tree::edit`) and
  reparses with the old tree. Input is read through
  `Text::chunk_at_byte`.
- Cancellation flag (an `AtomicBool` checked in the parse progress
  callback): set on close, language change, and shutdown. **Not** set for
  a newer revision: cancelling on every key would starve a large file
  whose parse never finishes between keys; the incremental reparse after
  it is cheap.
- Queries compiled lazily per language in the worker (25 ms for Rust,
  never at startup on the main thread). Highlighting runs
  `QueryCursor::captures` per window (`set_byte_range`, a match limit,
  rope-chunk `TextProvider`) and flattens the captures into
  non-overlapping spans: innermost capture wins; for one node, the first
  pattern wins (Tree-sitter highlight convention). Results go down the
  main loop's one channel and wake it (`Msg::Syntax`).

### Renderer (`flash-term`)

Per drawn span, the cache's spans in its byte range (binary search), a
monotone index while walking graphemes. Order: syntax, decorations,
search, selection and cursor. Lines without cached spans are drawn
unstyled (the editor has already requested them).

## Tests (acceptance)

- `SyntaxEdit` points: property test against a naive computation from
  old and new `String`s, multi-group changes, CRLF, multibyte, at the
  text's end.
- Incremental parse equals a fresh parse (tree S-expression) after random
  edit sequences, in `flash-syntax`.
- Span mapping: unaffected spans shift, edited spans stay provisional;
  results for an older revision are dropped; a result for revision R
  after R+3 commits is mapped through the log and installed; a result
  whose revision left the log is dropped.
- Worker: several jobs before one parse finishes → one result for the
  latest revision, edits concatenated (checked by the final tree matching
  a fresh parse); close cancels; saturated slot stays bounded.
- Renderer: keywords drawn in theme colors; edit shows provisional
  spans; theme reload restyles.
- pty test: a `.rs` file opens highlighted.
- Stress/bench: continuous typing on `large` (as Rust) while it parses,
  p50/p99/max per key recorded through the app's latency harness, idle
  mode; memory of the tree for `large` recorded (a size cap option is
  added only if the measurement asks for one).

## Left to the builder

- Exact capture → scope list and the default colors.
- Whether `SyntaxEdit` recording lives in `Document::commit` or in a
  helper called from it (must happen with both texts available).
- The match limit value and the per-window span cap.
