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

Fetched from `https://raw.githubusercontent.com/helix-editor/helix/<commit>/<path>`.
The first was fetched for the 11b parity table; the others on 2026-11-21
for the 11b-1 plan (macros, the jumplist, paste, window focus).

Generated here:
- `keys.tsv` (`python3 -I expand.py > keys.tsv`): one line per binding.
- `parity.tsv` (`python3 -I classify.py > parity.tsv`): the manifest.
