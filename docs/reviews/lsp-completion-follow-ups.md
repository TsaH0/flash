# LSP completion review follow-ups

Two findings remain open. The trigger-character issue was reproduced with clangd.

- [ ] **Honor language-server trigger characters.** With `auto-completion = true` and clangd attached, type `sample.` where `sample` is a C struct value. Pausing shows no popup; `Ctrl+Space` at the same cursor position shows members, and typing two letters (such as `co` for `completionProbe`) triggers the popup automatically. [`auto_completion_after_typing`](../../crates/flash-core/src/editor/auto_completion.rs#L133) requires two word graphemes. Read `completionProvider.triggerCharacters` from the server and send the corresponding completion context when one is typed. Add a regression test that does not press a completion shortcut.
- [x] **Apply additional edits when accepting a completion.** `completion_item` decodes `additionalTextEdits` against the request snapshot. Acceptance checks the popup revision and applies non-overlapping edits in one undoable transaction. Covered by `completion_adds_import_as_one_edit`, `overlapping_completion_leaves_text_unchanged`, and `completion_additional_edits_use_negotiated_offsets`.
- [ ] **Bound completion response processing.** The [reply handler](../../crates/flash-lsp/src/client.rs#L1451) sorts and converts the full response before filtering and truncating it to 500 items. Large responses can delay other language-server work even though the displayed list is capped. Benchmark a large response and look for a way to limit sorting and allocation while preserving matching and ranking.

## Baseline verification

- `cargo build --locked --release -p flash` succeeded.
- `cargo test --locked --workspace` passed: 1,158 passed, 4 ignored.
- A real clangd terminal smoke test confirmed the two-letter popup, Tab acceptance, and saving with `auto-completion = true` in the user config. These checks do not validate the proposed fixes.
