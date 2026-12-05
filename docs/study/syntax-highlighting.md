# Study: Syntax Highlighting in Dragon

A walkthrough of how a keystroke becomes colored text, what was wrong with
it (audit of 2026-12-04), why each fix is the right one, and what is still
open. Read it alongside the code: every section names the files involved.

## 1. The pipeline, end to end

```
 keystroke ──► dragon-core commit ──► SyntaxJob ──► dragon-syntax worker
                 (records edits)       (O(1) text     (parse, query,
                                        snapshot)       flatten)
                                                            │
 screen ◄── dragon-term render ◄── SpanCache ◄── SyntaxDone ┘
            (style per scope)      (mapped through later edits)
```

1. **Detection** (`crates/dragon-core/src/editor/syntax.rs`,
   `detect_language`). An exact extension match wins, then a
   case-insensitive one, then a first-line prefix (`#!/usr/bin/env python`).
   The languages and their extensions come from
   `crates/dragon-syntax/src/grammars.rs`; the app registers them at boot
   (`apps/dragon/src/main.rs`). `:language <name>` overrides detection.

2. **Recording edits** (`crates/dragon-core/src/syntax/mod.rs`). Each
   commit records its edits in Tree-sitter's coordinates (byte offsets and
   `(row, column)` points, before and after). Only the committing thread
   has both texts at hand, so this cannot happen on the worker.

3. **Asking for highlights** (`queue_syntax_jobs` in
   `editor/syntax.rs`). Per document, the editor computes the byte
   *windows* to highlight: the lines around each view (at most
   `WINDOW_BEFORE` + `WINDOW_AFTER` bytes, 32 KiB + 64 KiB), plus a
   picker preview's. If those windows at this revision were already asked
   for, nothing is sent. Otherwise a `SyntaxJob` carries the pending
   edits, an O(1) rope snapshot of the text, and the windows.

4. **The worker** (`crates/dragon-syntax/src/worker.rs`). One thread, one
   latest-wins slot per document. A new job for a document whose job has
   not started yet *merges* into it (edits concatenated, windows mapped
   through the edits), so the tree never misses an edit. A running parse
   is cancelled only when the document closes, never for a newer
   revision: cancelling on every key would starve a big file whose parse
   never finishes between keystrokes.

5. **Parsing** (`parse.rs`). If the job's edits start at the worker's last
   tree, the tree is edited and reparsed incrementally (cheap). Otherwise
   it is parsed from scratch. Text is fed from the rope's chunks, so no
   copy of the document is made.

6. **Querying** (`highlight.rs`, `highlight`). The language's highlight
   query runs over each window with a `QueryCursor`. A window whose matches
   overflow the cursor's match limit is rerun with a larger limit (×8,
   up to 2¹⁷), so deeply nested code is never silently left half-colored.

7. **Flattening** (`flatten`). Captures nest (a string inside a call
   inside a function) and several patterns can capture one node. Flatten
   turns them into sorted, disjoint spans: inside a node, an inner node's
   capture wins; for one node, the capture with the lowest *rank* wins.
   The rank encodes the precedence rule (section 2).

8. **Installing** (`highlights_done` in `editor/syntax.rs`;
   `crates/dragon-core/src/syntax/cache.rs`). The result is for an older
   revision if the user kept typing. Its spans are mapped through every
   commit since (starts move past text inserted at them, ends stay before
   it), unless that would cost more than `STALE_MAP_BUDGET` steps, in
   which case the result is dropped and a fresh one is already on its way.
   The `SpanCache` replaces spans inside the result's windows and keeps
   those outside, so scrolling away and back never blanks valid colors.

9. **Drawing** (`crates/dragon-term/src/render.rs`). Capture `name`
   becomes theme scope `syntax.name`, styled by the nearest prefix that the
   theme defines (`syntax.function.method` → `syntax.function` →
   `syntax`). The style table is rebuilt when the theme changes, so a
   lookup while drawing is a field read.

Nothing Tree-sitter does runs on the main thread, and the queries compile
lazily, on a language's first highlight. A grammar therefore costs build
time and binary size, never typing latency or startup time.

## 2. The precedence rule, and why it was the root bug

A query is a list of patterns. Often several match the same node. In
Python, the name in `print(x)` matches:

```scheme
(identifier) @variable                             ; pattern 0
((identifier) @constructor (#match? ...))          ; pattern 1 (not here)
(call function: (identifier) @function)            ; pattern 5
((call function: (identifier) @function.builtin)   ; pattern 6
  (#any-of? @function.builtin "print" ...))
```

Which one colors `print`? There are two possible conventions:

| Rule | Query style it needs |
| --- | --- |
| **First** pattern wins | specific rules first, fallbacks last |
| **Last** pattern wins | fallbacks first, specific rules last |

Tree-sitter's reference highlighter uses **last wins**: it keeps replacing
the current capture with any later pattern's capture of the same node
(`tree-sitter-highlight` 0.26.8, `highlight.rs`).

**What Dragon did.** It used *first wins*, with an extra heuristic: a
"specificity tier" (dotted names like `function.method` beat plain ones,
which beat `variable`/`punctuation`/`operator`). The queries it ran were
the ones shipped inside the grammar crates, and they disagree with each
other:

| Grammar query | Written for | Under first-wins + tiers |
| --- | --- | --- |
| Python | last wins (`(identifier) @variable` first) | `MAX_SIZE` → constructor, `def Bar` → constructor, `self` → variable |
| C | last wins | `f->go()` → property, not function |
| JSON | first wins | correct |
| TOML | neither: `(pair (bare_key)) @property` captures the whole pair | every key → type |
| Rust | last wins, but its constant regex ends in a stray `'` and never matches | `MAX_LEN` → constructor |

No single rule could make all of them right, and the tier heuristic only
moved the errors around.

**The fix (ADR-006).**
- `highlight()` ranks a capture by `precedence(pattern_index)`:
  `u32::MAX - pattern_index`, so the last pattern has the lowest rank and
  wins in `flatten`. The tier heuristic is gone.
- Every language's query is owned by Dragon, in
  `crates/dragon-syntax/queries/<language>/highlights.scm`, and written for
  that one rule. The upstream bugs are fixed there: the Rust constant
  regex, TOML keys, JSON keys, Python `self`/`cls`/classes/parameters.
- Related grammars compose by concatenation, which the rule makes safe:
  a later file overrides an earlier one.
  - C++ = `c/` + `cpp/`
  - JavaScript = `ecma/` + `javascript/` + `jsx/`
  - TypeScript = `ecma/` + `typescript/`
  - TSX = `ecma/` + `typescript/` + `jsx/`

**Reading a query.** Scan from the bottom: the first pattern from the end
that matches a node is the one you see. To make something more specific
win, put it *below* the general rule.

## 3. Two silent failure modes, and their guards

**Predicates the binding does not evaluate.** The Rust binding evaluates
`#eq?`, `#match?`, `#any-of?` (and their `not-`/`any-` forms). Any other
predicate, such as `#lua-match?`, is kept as a "general predicate" and
*not checked*: the pattern always matches. The Luau grammar's own query
uses `#lua-match?`, so `((identifier) @type (#lua-match? @type "^[A-Z]"))`
would have colored every name as a type.
*Guard:* the test `highlight_queries_use_only_evaluated_predicates` fails
for any pattern with a general predicate.

**Captures that are not highlights.** Queries use helper captures that a
predicate reads (`@_method`), spell-check markers (`@spell`), and
injection or scope bookkeeping (`@injection.*`, `@local.*`). Drawn as
highlights, a helper on the same node as a real capture can win and paint
the token in an unstyled scope (`syntax._method`).
*Guard:* `is_highlight()` in `highlight.rs` skips them. The Luau row for
`string.match(...)` in `added_languages_highlight_by_their_own_queries`
fails without it (it was checked both ways).

**An unstyled capture draws as plain text.** The C query's `@delimiter`
had no theme entry, so it was invisible as a bug.
*Guard:* `every_capture_has_a_default_theme_style` checks every capture
of every query against the default theme, prefix fallback included.

## 4. The regression tables

`crates/dragon-syntax/src/tests.rs` holds the expected capture of
concrete tokens:

- `highlights_follow_the_last_pattern_rule`: Rust, Python, C, TOML, JSON
  (each row was wrong before the fix);
- `added_languages_highlight_by_their_own_queries`: C++, JavaScript/JSX,
  TypeScript, Go, Bash, YAML, Luau.

A row is `(file name, source, token, nth occurrence, expected capture)`.
`capture_at` highlights the source as that file and returns the capture of
the span containing the token. When you change a query, add a row for
the token you meant to fix, and watch it fail first.

## 5. Grammars (ADR-007)

| Language | Crate (pinned) | Query |
| --- | --- | --- |
| Rust | `tree-sitter-rust` 0.24.2 | `rust/` |
| TOML | `tree-sitter-toml-ng` 0.7.0 | `toml/` |
| JSON / JSONC | `tree-sitter-json` 0.24.8 | `json/` |
| C | `tree-sitter-c` 0.24.2 | `c/` |
| C++ | `tree-sitter-cpp` 0.23.4 | `c/` + `cpp/` |
| Python | `tree-sitter-python` 0.25.0 | `python/` |
| JavaScript / JSX | `tree-sitter-javascript` 0.25.0 | `ecma/` + `javascript/` + `jsx/` |
| TypeScript, TSX | `tree-sitter-typescript` 0.23.2 | `ecma/` + `typescript/` (+ `jsx/`) |
| Go | `tree-sitter-go` 0.25.0 | `go/` |
| Bash | `tree-sitter-bash` 0.25.1 | `bash/` |
| YAML | `tree-sitter-yaml` 0.7.2 | `yaml/` |
| Luau, Lua | `tree-sitter-luau` 1.2.0 | `luau/` |

All resolve to `tree-sitter-language` 0.1.7, which the workspace pins so
the grammars stay buildable with the declared minimum Rust. Before this
audit, C++ was parsed with the C grammar, which cannot parse classes,
namespaces or templates. The queries are adapted from the grammars' own
MIT-licensed queries (`LICENSES/MIT-tree-sitter-queries.txt`).

**Adding a language:**
1. Pin the crate in the workspace `Cargo.toml`.
2. Add it to `crates/dragon-syntax/Cargo.toml`.
3. Add a `Grammar` to `grammars.rs`.
4. Write `queries/<name>/highlights.scm`, fallbacks first. List the node
   names from the crate's `src/node-types.json`: a misspelt one fails
   `every_grammar_parses_and_its_query_compiles`.
5. Add `[languages.<name>] comment-token` in `default-config.toml`, unless
   the language has no comments (JSON deliberately has none).
6. Add rows to a regression table.

## 6. Other fixes from the same audit

- A plugin lifecycle test loaded its fixture from a directory left over
  from the project's former name, while the init script ran from
  `/cfg/dragon/`. The resolution code was right; the fixture moved.
- An end-to-end agent test waited for the status line to show
  `agent://chat`, but the status line shortens the name when the config
  message (with the temporary directory's path) is long. It now waits for
  the dock's own title.
- A doc comment left behind by a deleted status-line function was
  removed, and a `let … else { return None }` became `?` (clippy).

## 7. Open weaknesses

- **Timing tests under load.** `a_100k_file_tree_is_listed_without_blocking_input`
  (key p99 latency) and the agent plugin's time budget can fail when the
  whole suite compiles and runs in parallel on a busy machine. Both pass
  alone. They measure the machine as much as the code.
- **No language injection.** Code inside Markdown fences, SQL in strings,
  or a script inside HTML is drawn as plain text: the worker parses one
  language per document.
- **Names that need resolution.** Syntax alone cannot tell a package from
  a variable (`fmt.Println` vs `s.Name` in Go) or a type from a constant
  in every case. Semantic highlighting from the language server would
  close this gap.
- **Detection by file name.** `Cargo.lock`, `Makefile` and `Dockerfile`
  have no extension to match. `LanguageInfo` knows extensions and
  first-line prefixes only.
- **Formatting drift.** `cargo fmt --check` reports diffs in many files.
  The drift predates this audit and was left alone to keep the change
  reviewable.
- **The old name** is gone from the code (2026-12-04): thread names,
  messages, temporary files, the language-server client name, and the
  trace header (`dragon_trace`) all say `dragon`. Traces recorded before
  the rename still replay through a serde alias.
