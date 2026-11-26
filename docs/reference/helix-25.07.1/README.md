# Helix 25.07.1 reference files

Verbatim copies of files from Helix (https://github.com/helix-editor/helix),
tag `25.07.1`, commit `a05c151bb6e8e9c65ec390b0ae2afe7a5efd619b`. They are
kept here for offline use: Stage 11's parity table, manifest and tests are
checked against them. Helix is licensed under the Mozilla Public License
2.0, whose text is in `LICENSES/MPL-2.0.txt`. The files are unmodified and
are not compiled into Flash. Flash code ported from them carries the MPL
notice in its own file (for example `crates/flash-core/src/motion/word.rs`).

| File here | Source path | sha256 |
|---|---|---|
| `keymap-default.rs.txt` | `helix-term/src/keymap/default.rs` | `6402b183bc77dac8aca6764e8485d56c1e380b74ac67463fcd1830c17dbda220` |
| `commands.rs.txt` | `helix-term/src/commands.rs` | `ac276f94062c537e949c0b0e80693b94bf9ead0b0ef49594fe87d46b9d522f8c` |
| `commands-typed.rs.txt` | `helix-term/src/commands/typed.rs` | `1ee0cd7caec76e7fa31b2f0605847261187c373ca49034725b47d47ea0ab1d4a` |
| `commands-lsp.rs.txt` | `helix-term/src/commands/lsp.rs` | `b157b630ab9618176ce70f03c24d9a9c062cd3bcfd6015c3dce806bbc6325d8f` |
| `view.rs.txt` | `helix-view/src/view.rs` | `9a50250b6dbec011bc6d32cfd2ed7b0a305938eb5a0629effedf9821257027e9` |
| `tree.rs.txt` | `helix-view/src/tree.rs` | `ba345d765baccd3177c6e4839dd0fce8b92760c881b79eafba72632d501e8823` |
| `view-editor.rs.txt` | `helix-view/src/editor.rs` | `e9969abee5ba5aad6b8fb6e01d2d4b492262d754b8eac8756b9a041220f8ba48` |
| `core-search.rs.txt` | `helix-core/src/search.rs` | `5ce8fcc19c4e12bf761b56cd1c37a9e969b95f3f9a1d4a70498cc9cf98275ac5` |
| `core-selection.rs.txt` | `helix-core/src/selection.rs` | `3b19c1d040dfc63a94de5213987a3eedf68eaa9a48d80409005f179bedfd4097` |
| `view-register.rs.txt` | `helix-view/src/register.rs` | `1ba9a2ebf2287d623560664dd1cceb61fd8acd078bce137832ffc50415982589` |
| `view-lib.rs.txt` | `helix-view/src/lib.rs` | `ada0da9dbd2da484d5ed2cee7a11d5b60c33fff7d5b86d6965fa084d809f1864` |
| `core-history.rs.txt` | `helix-core/src/history.rs` | `27505615855e5a2d368d04b9cbb2f98bdf8d0cfa78d7191e504da49c0db5501c` |
| `core-increment-integer.rs.txt` | `helix-core/src/increment/integer.rs` | `9ab5b79fa51406b17020a4ca01f1880afe14c2be52a6515c67e912e5b79a3655` |
| `core-textobject.rs.txt` | `helix-core/src/textobject.rs` | `47cbbbebd761ea51c8f1a09500649e6c9b12de6ccd7073123dde3cc310733898` |
| `core-surround.rs.txt` | `helix-core/src/surround.rs` | `49ca553363322c27f9278550ed48993d1a19cb22b7cb825ac749cf1db71e2f5b` |
| `core-match-brackets.rs.txt` | `helix-core/src/match_brackets.rs` | `f9a0f61c06d79400d58e7f474ea957337912390bb1f6d9699dd6a60d99f3b82b` |
| `core-comment.rs.txt` | `helix-core/src/comment.rs` | `1d3405be4eb1ac8e5f68a46a165040938eb187375a943966f37d6b3d831647d5` |
| `core-movement.rs.txt` | `helix-core/src/movement.rs` | `56f46be248f02e268b94e78eddf010061b8f746995dd7579dce9256b5afb3976` |
| `queries-rust-textobjects.scm.txt` | `runtime/queries/rust/textobjects.scm` | `4479b2496fb55dddfb3be40dc7074926b8a82ef34f3049b8dc47eb65191edeae` |
| `queries-c-textobjects.scm.txt` | `runtime/queries/c/textobjects.scm` | `58b22dde46f73ab9ba3181ef3f043836fd8c27894b7876ec24f5711bb8516e72` |
| `queries-python-textobjects.scm.txt` | `runtime/queries/python/textobjects.scm` | `07a7f0ab5bb4f9668306b9db2511e0b10244b97eae71c5d02eb2c21485a4131b` |
| `ui-picker.rs.txt` | `helix-term/src/ui/picker.rs` | `a35768f56d815aa2bb90f1a58f736334203ecfc95b07f3181bbd8771b0eaea5c` |
| `ui-mod.rs.txt` | `helix-term/src/ui/mod.rs` | `39d4edc66b78859b15a434cc721ef458f5445178bf19adaf8c5db87e250db5cd` |
| `term-lib.rs.txt` | `helix-term/src/lib.rs` | `5c06dcd99850b49c1ce64315a8e2d739207c60efaa8051cf0dbf1e8d9d0be0b3` |

Fetched from `https://raw.githubusercontent.com/helix-editor/helix/<commit>/<path>`.
The first was fetched for the 11b parity table; the others on 2026-11-21
for the 11b-1 plan (macros, the jumplist, paste, window focus) and its
Tasks 1–4 (finds, `put_cursor`, `repeat_last_motion`, registers,
`align_view`, `last_edit_pos`, integer increment; the last is ported
verbatim to `crates/flash-core/src/increment.rs`). The text-object,
surround, bracket, comment and movement sources and the three
`textobjects.scm` queries were fetched on 2026-11-21 for the 11b-2 plan.
The picker, `ui/mod.rs` (`file_picker`) and `lib.rs`
(`filter_picker_entry`) were fetched on 2026-11-27 for the 11c-2 plan.

Generated here:
- `keys.tsv` (`python3 -I expand.py > keys.tsv`): one line per binding.
- `parity.tsv` (`python3 -I classify.py > parity.tsv`): the manifest.
