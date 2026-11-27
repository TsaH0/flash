# Neovim defaults vs. personal configuration

This is input to the Vim-default feature request, not an implementation plan.
The stock reference was the installed `nvim --clean` (Neovim
`0.13.0-dev-2152+gf2f87f5fc5`). The personal side was inspected in
`~/.config/nvim`: `init.lua`, the Lua config and plugin specs, and
`lazy-lock.json`. Plugin and buffer-local mappings below are from source; not
every lazy-load, filetype, or LSP combination was run.

## Stock preset

Use a pinned stock Neovim build for parity tests. Test actual commands with
text, cursor, mode, selection, register and undo assertions. For example:
`dw`, `ciw`, `d2w`, `dd`, `.`, `v` / `V` / `Ctrl-v`, and `Ctrl-w` window
commands. Test bundled defaults (e.g. `gc` / `gcc`, `[d` / `]d`, and the
`gr*` LSP family where applicable) separately from core motions and operators.
`nvim_get_keymap()` lists explicit mappings, not built-in commands such as
`dw`; use stock help and behavior tests too. Track unsupported features rather
than silently substituting Helix behavior.

## Personal overrides and additions

Here, **Space** is the configured leader and **backslash** the local leader.
None of these should override the stock preset by default.

| Area | Personal configuration |
| --- | --- |
| Motions and scrolling | `H` → `^`, `L` → `$`, `gH` → `0` in Normal, Visual and Operator-pending. Uncounted Normal/Visual `j/k` use screen rows; counted `j/k` use logical lines. `n/N` center and open folds; `Ctrl-d/u` center. |
| Insert and command line | Insert `Ctrl-c` acts as Escape, including Visual Block insert completion. Insert `Ctrl-p/n/b/f/a/e` move up/down/left/right/start/end; `Alt-b/f` move by word. Command-line `Alt-b/f` and `Ctrl-a` do the same word/start motions there. Blink can take precedence while its menu is open. |
| Editing and search | `[Space` / `]Space` insert blank lines; Normal Escape clears search highlighting. Visual `</>` reselect, `J/K` move selections, `p` replaces without yanking. `Space v` opens very-magic substitution for the selection or whole file. |
| Clipboard, files, windows | `Space a` selects all; `Space y/Y/p/P` use the system clipboard, which is also the default register via `unnamedplus`. `Space w/q` write/quit; `:w` range handling is customized. `Ctrl-h/j/k/l` switch windows, `Ctrl`+arrows resize, and `Space \|` splits right. Terminal Escape twice leaves Terminal mode. |
| Explorer and pickers | `Space e/E/pv`, `-`, and `:Yazi` open a custom Lua Yazi-style browser (not Oil or the Yazi executable). `Space -` invokes the bundled directory browser. Telescope adds `Space Space` / `Space ff`, `Space /` / `Space fg`, `Space fb` and other file, grep, buffer, marks, symbols and Git pickers. |
| Jumps, objects and surround | `flash.nvim` binds Enter for labeled jumps in Normal/Visual/Operator-pending, adds labels to `f/F/t/T`, uses Normal/Operator-pending `S` for syntax selection and Operator-pending `r` for remote jumps. `mini.nvim` adds `ys`, `yss`, `ds`, `cs`, Visual `S`, extra text objects (including functions/classes/blocks), auto-pairs and Alt-hjkl movement. These are not stock Neovim bindings. |
| LSP and diagnostics | Native LSP with nvim-lspconfig server definitions; buffer-local `gd/gD/gr/gi/gy/gI/gO`, `K` hover and `Ctrl-k` signature help; `Space rn/ca/cl` for rename/actions/codelens. Check the custom `gr` prefix and `gO` against stock behavior. `Space cd/ud` show/toggle diagnostics; stock `[d` / `]d` are not personal additions. |
| Completion and formatting | Blink + friendly-snippets supply LSP, path, snippet and buffer completion, docs and ghost text. `Ctrl-Space` opens/toggles docs, Enter accepts, Tab/Shift-Tab and Ctrl-n/p navigate as applicable. Conform configures formatter chains, format-on-save, `Space cf` and `Space uf`. |
| Build, Git and project tools | `Space cc/cr/ck/co` prompt/recompile/stop/show quickfix. `[q` / `]q` already exist in stock; local mappings explicitly call `:cprev` / `:cnext`. Gitsigns adds `[h` / `]h`, `ih` and hunk actions; Snacks adds Lazygit, blame and browse. Todo-comments overrides stock tag navigation on `[t` / `]t`. Trouble adds diagnostics/outline/quickfix panels; Grug Far adds project replacement. Local cptui adds the `Space cp…` workflow. |
| UI and editor policy | Live Noctalia colors, Lualine, Which-key, Noice popup command line, Tree-sitter grammars/context/folding, rainbow delimiters, relative numbers, soft wrap, persistent undo without swap, smart-case search, custom indentation, yank highlighting and autosave on buffer departure/focus loss/exit. `Space U` and `Space mc` are custom shortcuts around bundled undo-tree and native multicursor facilities. Lean and Marimo have dedicated plugin specs. |

The plugin lockfile is not an active-feature list: Bufferline remains in the
lockfile but is disabled in the current spec. Some older config notes also
describe past mappings or plugins (e.g. `gh/gl` or Oil); the current Lua
files take precedence.
