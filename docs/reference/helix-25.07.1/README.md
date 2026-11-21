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

Fetched from `https://raw.githubusercontent.com/helix-editor/helix/<commit>/<path>`.
The first was fetched for the 11b parity table; the others on 2026-11-21
for the 11b-1 plan (macros, the jumplist, paste, window focus) and its
Tasks 1–4 (finds, `put_cursor`, `repeat_last_motion`, registers,
`align_view`, `last_edit_pos`, integer increment; the last is ported
verbatim to `crates/flash-core/src/increment.rs`).

Generated here:
- `keys.tsv` (`python3 -I expand.py > keys.tsv`): one line per binding.
- `parity.tsv` (`python3 -I classify.py > parity.tsv`): the manifest.
