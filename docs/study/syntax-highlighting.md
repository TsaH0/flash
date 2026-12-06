# Syntax highlighting in Flash

[Study index](README.md) · [Architecture](architecture.md) · [Plugin lifecycle](plugin-lifecycle.md)

If `print(x)` has the wrong color, Flash may have picked the wrong
language, the query may have assigned the wrong **capture** (a label such
as `function.builtin`), or the theme gives that capture a different style than
you expect. Start with `:language` to see the current document's language and,
if highlighting is disabled, why. `:language python` explicitly selects Python;
`:language none` explicitly selects no language.

## How an edit reaches the screen

```text
Editor thread                          Syntax worker
-------------                          -------------
commit text + record edits
queue a snapshot and windows -------> reuse or parse a Tree-sitter tree
                                       run highlight queries in windows
check result and update cache <------- return spans and their revision
draw cached spans with theme styles
```

1. **Choose a language.** Both frontends register the languages in
   [`grammars.rs`](../../crates/flash-syntax/src/grammars.rs). The
   [core detection code](../../crates/flash-core/src/editor/syntax.rs) looks
   for an exact extension first, then a case-insensitive extension, then a
   registered first-line prefix (for example a Python shebang). An explicit
   language choice overrides detection. A language can be selected even when
   the `syntax` option or `syntax-max-bytes` limit disables highlighting.
2. **Send a job.** The core records Tree-sitter edit coordinates at commit
   time, when it can describe the text before and after the edit. A
   `SyntaxJob` carries a cheap rope snapshot, pending edits, and the byte
   windows around visible views or a picker preview. These windows restrict
   the query work; the parser still sees the document. Already requested
   windows at the same revision don't need another job.
3. **Coalesce and parse.** The [worker](../../crates/flash-syntax/src/worker.rs)
   keeps at most one waiting job per document. Coalescing can carry forward a
   continuous chain of edits; if the chain can't be reused, the worker can
   parse from scratch. A running parse isn't cancelled just because a newer
   edit arrives, so steady typing doesn't prevent all results. In
   [`parse.rs`](../../crates/flash-syntax/src/parse.rs), the worker reads rope
   chunks directly. It can reparse incrementally when the language is the
   same and the edit batch starts at the cached tree's revision. On a scroll
   with no edits it can query new windows without reparsing.
4. **Query and flatten.** [`highlight.rs`](../../crates/flash-syntax/src/highlight.rs)
   queries each window and turns captures into ordered, non-overlapping
   spans. A window that exceeds Tree-sitter's match limit is retried with a
   larger limit, up to a cap. A span only identifies a byte range and a
   capture; it doesn't specify a color.
5. **Install and draw.** The core rejects results from obsolete syntax
   sessions and can map a slightly older result through subsequent edits.
   Results that are too expensive or no longer possible to map are dropped.
   The [`SpanCache`](../../crates/flash-core/src/syntax/cache.rs) replaces spans
   in the result's windows without clearing unrelated windows. Both
   frontends draw those cached spans using `syntax.<capture>` styles. Missing
   scopes fall back by prefix: `syntax.function.builtin` can use
   `syntax.function` if the theme has no built-in-specific style.

## Which capture wins?

A grammar defines the tree's node types. A **query** matches patterns against
that tree and labels the nodes it captures. In the
[Python query](../../crates/flash-syntax/queries/python/highlights.scm), the
following simplified patterns all match the `print` identifier in `print(x)`:

```scheme
(identifier) @variable
(call function: (identifier) @function)
((call function: (identifier) @function.builtin)
 (#any-of? @function.builtin "print"))
```

`print` gets `@function.builtin` because **the last matching pattern wins
for the same node**. Put general fallbacks first and exceptions later. This
is separate from nesting: when different node ranges overlap by containment,
an inner capture covers its own range, and the outer capture can still style
the surrounding text. Capture names don't get extra priority for being more
specific or having more dots.

Flash owns its highlight queries so all languages follow the same rule.
Related grammars concatenate their queries in a fixed order; for example,
C++ runs C's patterns followed by the C++ additions. See
[ADR-006](../DECISIONS.md#adr-006-flash-owned-highlight-queries-last-pattern-wins)
for why Flash dropped its earlier first-pattern and capture-tier heuristic.

## Debug or change a query

1. **Check detection.** Run `:language` on the actual file. If the language
   is right, find its query (including any composed files) in the table below.
2. **Check the node and match.** Look up the node in the grammar crate's
   `src/node-types.json`. Read patterns from the end to find which one wins
   for that node. When using a predicate, stick to Tree-sitter's evaluated
   text predicates (`#eq?`, `#match?`, `#any-of?` and their supported variants).
   An unhandled general predicate such as `#lua-match?` doesn't filter matches
   in Flash.
3. **Check the style.** A real highlight capture needs a `syntax.<capture>`
   style or a usable prefix in the
   [default config](../../crates/flash-core/src/editor/default-config.toml).
   Helper captures like `@_method`, spell markers, and `@injection.*` or
   `@local.*` bookkeeping aren't drawn as highlights.
4. **Add a regression case.** In the [syntax tests](../../crates/flash-syntax/src/tests.rs),
   add a row with `(file name, source, token, occurrence, expected capture)`
   to `highlights_follow_the_last_pattern_rule` or
   `added_languages_highlight_by_their_own_queries`. The test checks the
   capture, not the theme's RGB values. Run the focused test to reproduce
   the error, apply the query fix, then run the package suite:

   ```sh
   cargo test --locked -p flash-syntax highlights_follow_the_last_pattern_rule
   cargo test --locked -p flash-syntax
   ```

The suite also checks that queries compile, that their predicates are evaluated,
that every drawn capture resolves to a default style, and that incremental
parsing agrees with a fresh parse.

## Supported grammars

Query directories below are relative to
[`crates/flash-syntax/queries/`](../../crates/flash-syntax/queries/).
[`grammars.rs`](../../crates/flash-syntax/src/grammars.rs) is the source of
truth for extensions, aliases, and text-object query availability. Exact
parser versions are pinned in the [workspace manifest](../../Cargo.toml).

| Language | Highlight query directories, in order |
| --- | --- |
| Rust | `rust/` |
| TOML | `toml/` |
| JSON / JSONC | `json/` |
| C | `c/` |
| C++ | `c/` + `cpp/` |
| Python | `python/` |
| JavaScript / JSX | `ecma/` + `javascript/` + `jsx/` |
| TypeScript | `ecma/` + `typescript/` |
| TSX | `ecma/` + `typescript/` + `jsx/` |
| Go | `go/` |
| Bash | `bash/` |
| YAML | `yaml/` |
| Luau / Lua | `luau/` |

To add a language, pin its parser in the workspace, add the dependency in
[`flash-syntax/Cargo.toml`](../../crates/flash-syntax/Cargo.toml), register
its grammar and detection rules, and add a Flash-owned query. Add a
`[languages.<name>]` `comment-token` in the default config if the language
supports comments, and add capture regression cases. See
[ADR-007](../DECISIONS.md#adr-007-grammar-set-2026-12-04) for grammar choices.

## What this pipeline doesn't do

- **Language injection:** Flash doesn't start a second parser for an embedded
  language inside a document.
- **Semantic tokens:** These colors come from syntax queries, not from a
  language server resolving symbols. LSP is a separate pipeline.
- **Basename detection:** Automatic detection uses extensions and first-line
  prefixes, not a filename such as `Makefile`. Use `:language <name>` to
  select a supported language manually.
