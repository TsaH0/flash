<h1 align="center">
  <img src="docs/assets/flash-logo.svg" width="96" height="96" alt="Flash lightning bolt"><br>
  Flash
</h1>

<p align="center"><strong>A selection-first terminal editor built for low input latency.</strong></p>

<p align="center">
  <a href="#getting-started">Getting started</a> ·
  <a href="#configuration">Configuration</a> ·
  <a href="#development">Development</a> ·
  <a href="docs/PLAN.md">Roadmap</a>
</p>

Flash is a modal text editor written in Rust, with an editing model inspired by
[Helix](https://helix-editor.com/) and [Kakoune](https://kakoune.org/). Select
what you want to change, then apply a command to every selection at once.

Flash is in active development. Its default keymap follows Helix where
implemented; Flash is not a drop-in replacement for Helix or Neovim.

## Features

- **Selection-first editing.** Edit multiple selections at once, create them
  with a regular expression, or select structural text objects.
- **Code navigation.** Fuzzy pickers for files, buffers, commands, and jumps;
  an opt-in language server client for completion, diagnostics, definitions,
  symbols, and references.
- **A focused terminal interface.** Split panes, incremental Tree-sitter
  highlighting, customizable keymaps and themes, and a compile pane you can
  use to jump to errors.
- **Measured responsiveness.** Work such as syntax parsing, file listing, and
  picker ranking runs off the input loop. See the recorded
  [benchmarks](bench/results/) for measurements.

## Getting started

Build from source on Linux with Rust 1.89 or newer, a C compiler (for the
bundled Tree-sitter parsers) and a C++17 compiler (for the bundled Luau
plugin VM; `c++`, `g++` or `clang++` on `PATH`, or set `CXX`).

```sh
git clone https://github.com/TsaH0/flash.git
cd flash
cargo build --locked -p flash
./target/debug/flash README.md
```

Try this in a scratch buffer: run Flash without a filename, press `i`, type
`red red`, and press `Esc`. Press `%` to select the buffer, then press `s`,
type `red`, and press `Enter` to select both matches. Press `c`, type `blue`, and press `Esc` to change both
at once.

| Keys | Action |
| --- | --- |
| `Space f` / `Space F` | Find files from the workspace root / current directory |
| `Space b` | Switch buffers |
| `Space ?` | Browse commands and their keybindings |
| `Space s` / `Space S` | Browse document / workspace symbols (LSP) |
| `g d` / `g r` | Go to definition / find references (LSP) |
| `Space x` | Run a compile command |
| `:w` / `:q` | Save / quit |
| `:cd <dir>` / `:pwd` | Change / show the working directory |

See the [default configuration](crates/flash-core/src/editor/default-config.toml)
for the full keymap.

## Configuration

Flash reads `$XDG_CONFIG_HOME/flash/config.toml`, or
`~/.config/flash/config.toml` if `XDG_CONFIG_HOME` is unset. Use
`--config <file>` to try a different configuration and `:config-reload`
to reload it without restarting.

```toml
[options]
line-numbers = "relative"
lsp = true
```

Add `auto-pairs = true` under `[options]` to pair parentheses, brackets, braces,
quotes, and backticks in Insert mode. Type the closing delimiter to move past
it, or press Backspace between an empty pair to remove both characters.
Auto-pairing is off by default and does not change pasted text.

Insert mode indents as you type. Enter keeps the line's indent and adds one
level after `{`, `(` or `[` (or after `:` in Python). Between a bracket and its
closer, the closer moves to its own line. A closing bracket typed on a blank
line takes its opener's indent. `o` and `O` open indented lines, and `x c`
keeps the indent of the line it changes. Tab and Backspace move between indent
stops. Each file's indent is detected from its text (tabs, or a number of
spaces), else it is `tab-width` spaces. `>`, `<` and the format plugin use the
same indent: when a project has no `.clang-format`, clang-format and the
language server's formatting are told it. Set `auto-indent = false` under
`[options]` to type plain line breaks and tabs.

In Normal mode, when the cursor rests on a word for a moment, Flash gives the
word's other whole-word occurrences on screen a gray background. Moving or
editing clears them. Restyle them with `"ui.cursor-word"` under `[theme]`, or
set `cursor-word = false` under `[options]` to turn this off.

Set `picker-style = "zed"` under `[options]` for compact, top-centered
pickers and a minimalist command palette (`Space ?`) in the terminal and GUI.
Try it live with `:set picker-style zed`; switch back with
`:set picker-style classic` (the default).

In Insert mode, `Ctrl-F` / `Ctrl-B` move forward / backward by one character,
and `Ctrl-A` / `Ctrl-E` go to the start / end of the current line.

The command line (`:`) suggests commands, and after `set` or `setlocal` option
names, then a bool's or a choice's values. Tab and Shift-Tab (or Down and Up)
cycle through the suggestions for what you typed; typing again ends the cycle.
After `cd`, it suggests the directories of what you typed (`~/`, `/`, `../`
work; hidden ones once you type a `.`); Tab on the only match goes on inside
it, as Emacs' `C-x C-f` does. `:cd` alone goes home and `:cd -` goes back.
After it, `Space F`, files opened by a relative path, global search and new
terminals use the new directory; files already open stay where they are.
Use `:set cmdline-style minimal` for a borderless bottom bar with suggestions
above it, or `:set cmdline-style zed` for a compact top-centered panel.
Both work in the terminal and GUI. The older looks are `classic` (bottom
line), `noice` (floating popup with `cmdline-position`), and `flow` (wide
top palette). Save your choice as `cmdline-style = "minimal"` (or the style
you prefer) under `[options]`.

The default, `auto`, uses `zed` for `:` and leaves other prompts in the
frontend's original style. `cmdline-border` is `rounded`, `single`,
`double`, `heavy` or `none`; `cmdline-suggestions = false` turns off the
suggestion list.

### Themes, inline diagnostics, notifications & customization

Flash ships with **12 built-in themes** (`default`, `tokyo-night`,
`catppuccin-mocha`, `catppuccin-latte`, `gruvbox-dark`, `gruvbox-light`,
`kanagawa`, `rose-pine`, `nord`, `dracula`, `one-dark`, `everforest`). Switch
live with `:theme <name>`, `:theme-next`, or `:theme-prev`, or set `theme`
under `[options]` (any `[theme]` entries in your `config.toml` still override
individual scopes on top of the active preset).

**Helix-style inline diagnostics** appear right next to lines when LSP
diagnostics are present, with automatic gutter signs (`diagnostic-signs = true`)
and compact statusline counts (`statusline-diagnostics = true`). Toggle them
live with `:toggle-diagnostics`, or tune `inline-diagnostics`
(`off`, `cursor-line`, `all`), `inline-diagnostics-severity`,
`inline-diagnostics-other-lines`, `inline-diagnostics-max-len`, and
`inline-diagnostics-prefix` (`helix`, `icons`, `minimal`, `ascii`).

**Notifications & toasts** support semantic levels (`info`, `success`, `warn`,
`error`, `progress`), optional titles, and history (`:notifications`, `:toast-dismiss`,
`:notify <level> <message>`). Customize placement (`toast-position`), borders
(`toast-border`), icons (`toast-icons`), timeout (`toast-timeout-ms`), stack
size (`toast-max`), and routing (`notifications`).

```toml
[options]
theme = "tokyo-night"
line-numbers = "relative"
cursor-line = true
scrolloff = 5
color-column = 100
indent-guides = true
render-whitespace = "trailing"
popup-border = "rounded"
statusline-separator = "pipe"
statusline-diagnostics = true
lsp = true
inline-diagnostics = "all"
inline-diagnostics-severity = "hint"
inline-diagnostics-other-lines = "warning"
inline-diagnostics-prefix = "helix"
toast-position = "top-right"
toast-border = "rounded"
toast-icons = "on"
toast-timeout-ms = 4000
toast-max = 4
gui-cursor-animation = true
```

### Plugins

Flash runs Luau plugins. At startup it runs
`$XDG_CONFIG_HOME/flash/init.luau` (or `~/.config/flash/init.luau`, or the
file given with `--init <file>`) after `config.toml`. The init script can
load other plugins:

```lua
local ed = ...
ed:load_plugin("lines.luau") -- relative to the init script's directory
```

`plugins/lines.luau` in this repository is a line-wise editing mode written
entirely as a plugin: copy it next to your init script, then press
`Space l` to enter it and `J`/`K` to move lines. `:plugin-list`,
`:plugin-reload <name>` and `:plugin-unload <name>` manage loaded plugins;
`:plugin-load <file>` loads one by hand. Plugins reach files, opens and
the system clipboard only through grants in `config.toml`, never through
Flash's own commands. The API is documented in
[docs/reference/plugins.md](docs/reference/plugins.md).

#### The explorer

`Space e` opens a file explorer at the focused file's directory: the
parent directory, the current one and a preview in one frame (only the
current one in a narrow terminal). `j`/`k` move, `l`/`Enter` enter a
directory or open a file (`C-s`/`C-v` in a split), `h`/`-` go up, `a`
creates (`name/` makes a directory), `r` renames, `Space` marks, `y`/`x`/`p`
copy, cut and paste, `d` trashes and `D` deletes (each asks first), `.`
shows hidden files, `/` filters, `?` lists the keys, `q` closes. It is a
bundled plugin, loaded on first use, with default grants to read, write,
trash and open files under your home directory; replace them with
`[plugins.explorer] allow = [...]` (`allow = []` revokes them), or turn it
off with `[plugins] disabled = ["explorer"]`. `:plugin-panel` lists the
plugins with their cost, their grants and the VM's heap.

#### Git

`Space g` shows the repository's status in sections (staged, unstaged,
untracked) beside the selected file's diff:
- `s` and `u` stage and unstage;
- `X` discards a file's changes, after asking;
- `c` writes a commit message (`C-c C-c` commits);
- `b` lists branches (`ret` checks one out, `n` creates one);
- `l` shows the log with each commit's diff.

It runs `git` itself (its default grant `run:git`), never a shell.

#### Terminals

`C-/` toggles a shell in a bottom dock, and `Space G` opens lazygit in a
float. Shells also work like zellij panes and tabs (on Alt), in normal
and insert mode and inside a terminal (Alt may stay held for the second
key):
- `A-p n` opens a shell in a new pane (beside, or below in a narrow tile;
  `A-p d` below, `A-p r` right; `A-n` from a terminal), and `A-p x`
  closes the focused pane (its shell ends);
- `A-p h/j/k/l`, `A-h/j/k/l` or `C-h/j/k/l` move between panes (closing
  a pane focuses its neighbour);
- `A-t n` opens a shell as a new tab in the current tile, `A-t x` closes
  it (the tile stays and shows the previous buffer), and `A-t h` / `A-t l` show the previous / next buffer. Each shell
  is listed in `Space b` as `terminal N`, so you can switch to it there.

Focusing a shell pane sends your keys to it; `C-\` (or `Esc Esc`)
returns to normal mode, and `i` goes back in.

#### Competitive programming

A problem lives in `./problems/<name>/`: `main.cpp` or `main.py`, and
`tests/<n>.in` / `<n>.out`.
- `Space t` compiles the focused problem and runs its tests, with the
  verdicts in a dock (AC, WA with the first difference, TLE, RE, CE).
- `:cp-new` makes a problem, and `:cp-add-test` adds a test.

It needs your grant first:

```toml
[plugins.cp]
allow = ["run:g++", "run:python3", "run:./problems/", "fs.read:.", "fs.write:.", "open:."]
```

#### A coding agent

`Space a` opens a dock where you talk to a coding agent: Claude Code
(`claude`, the default) or pi (`:set agent-backend pi`), or another
plugin's backend. `i` asks, the reply streams in with one line per tool
call, `C-c` stops, `n` starts a new session, `q` closes the dock.
`:agent-ask-selection` asks about the selection, with its file and
lines. When a turn ends, open buffers of the files the agent edited
reload.

`Space A` lists the files agents edited, each with its diff against the
content before the agent; `r` reverts one, after asking. The changed
lines carry a sign in their buffers. Claude Code run outside Flash can
report its edits too, through a hook (see the reference).

```toml
[plugins.agent]
allow = ["run:claude", "fs.read:."]
[plugins.agent-files]
allow = ["fs.read:.", "fs.write:.", "open:.", "run:git"]
```

#### Notes

Markdown notes in the manner of Obsidian. In a `.md` file, headings,
emphasis, `[[wikilinks]]`, `#tags`, tasks and code are styled on screen,
and `g f` on a link opens its note (made if missing). `Space n` then `f`
finds a note, `n` makes one, `d` opens today's daily note, `b` lists the
backlinks, `t` browses by tag, `l` inserts a link, `x` toggles a task,
and `p` shows the note rendered beside it. The vault is `notes-dir`
(default: where Flash started).

```toml
[plugins.notes]
allow = ["fs.read:.", "fs.write:.", "open:."]
```

#### Mail

`Space i` (inbox) reads mail through [notmuch](https://notmuchmail.org), as
Emacs's notmuch.el does: threads beside the selected one, `s` to search,
`a` to archive, `u` for unread, `f` to flag, `d` to delete, `r`/`R` to
reply, `c` to compose; `C-c C-c` sends through `sendmail` (or `msmtp`,
`:set mail-send msmtp`). Set your address with `mail-from`. Fetching
mail is notmuch's (`notmuch new`).

```toml
[plugins.mail]
allow = ["run:notmuch", "run:sendmail"]
```

`:lua <code>` evaluates Luau as you, as Emacs's `M-:`. How Flash's plugin
API maps to Emacs's ways of extending the editor is in
[docs/reference/emacs-parity.md](docs/reference/emacs-parity.md).

Language servers are installed separately. For Rust, the defaults already
configure `rust-analyzer`; put it on your `PATH` and open a Rust file in a
Cargo project. The default configuration also shows how to add your own
server under `[language-server.<name>]`.

## Development

| Path | Role |
| --- | --- |
| [`apps/flash`](apps/flash/) | CLI and terminal event loop |
| [`apps/flash-gui`](apps/flash-gui/) | Experimental GPU window (`wgpu`, `winit`): the same editor and workers, drawn natively |
| [`crates/flash-core`](crates/flash-core/) | Headless editor, editing transactions, and history |
| [`crates/flash-term`](crates/flash-term/) | Terminal input and rendering |
| [`crates/flash-syntax`](crates/flash-syntax/), [`crates/flash-lsp`](crates/flash-lsp/), [`crates/flash-pick`](crates/flash-pick/) | Syntax, language server integration, and fuzzy ranking |

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

See [project status](docs/STATUS.md) for progress and
[design decisions](docs/DECISIONS.md) for the rationale behind the implementation.

## Credits

Flash draws on Helix and Kakoune for its editing model and uses
[Crop](https://github.com/nomad/crop) for text storage and
[Tree-sitter](https://tree-sitter.github.io/tree-sitter/) for syntax parsing.
Code and queries adapted from Helix retain their
[MPL-2.0 notices](LICENSES/MPL-2.0.txt).
