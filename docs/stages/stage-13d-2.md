# Stage 13d-2 — Terminal panes

Status: **done** (2026-11-29). Built on the owner's instruction to carry
on without stopping at each gate; this report is for review afterwards.
Branch `stage-13d`. Plan: `docs/superpowers/plans/2026-11-29-stage-13d-terminal-net-watch-theme.md`
(`f11bd35`). How it was built: DECISIONS 162. This closes Stage 13d.

## Commits

| Part | Commit | What |
|---|---|---|
| Task 6 | `d5a32a7` | Terminal screens in the core, the `terminal` mode, key encoding, drawing |
| Task 7 | `498503b` | `ed:terminal` on `alacritty_terminal` and a PTY |
| Task 8 | `e9a3318` | The bundled terminal plugin: a shell dock on `C-/`, lazygit on `space G` |

## New dependency

`alacritty_terminal = "=0.26.0"` (`default-features = false`), in the app
crate only (PLAN §3 rule 7).
- **Why:** the owner said "do whatever is faster". It is Alacritty's own
  emulator crate, the one Zed and Lapce embed: VT parsing, the grid, wide
  characters, modes, and the PTY with its reader thread.
- **Cost:** its dependencies (`vte`, `polling`, `rustix-openpty`,
  `signal-hook` 0.4, `piper` and a few small crates) were all in the
  local cache. The MSRV stays 1.89.

## What was built

- **Core (Task 6).** A terminal is a read-only, pathless scratch buffer
  the plugin owns, with a `TermScreen` (cells, cursor, title, modes,
  whether it ended).
  - The renderer draws it into its pane: top-left, clipped, no gutter.
  - The `terminal` mode sends what it does not bind as xterm encodes it:
    keys, pastes (bracketed if the program asked), and the keys of an
    abandoned sequence, in order. The input goes out as
    `Request::TerminalInput`, and closing the buffer asks for the
    program to go (`Request::TerminalClose`).
  - Defaults: `[keys.terminal] "esc esc" = "terminal-leave"`, plus the
    `terminal-enter` command.
- **The host (Task 7):** `apps/flash/src/terminals.rs`. Per terminal it
  keeps an alacritty `Term` behind its `FairMutex`, a `tty::Pty`, and the
  `EventLoop` thread that reads the PTY.
  - **Wakes:** a dirty flag means at most one `Msg::Term` wake is queued
    per terminal between two refreshes. The main loop copies the dirty
    screens once a frame, before drawing.
  - **Answers:** what the program asks the terminal (`CSI 6n`,
    `CSI 18t`) is answered on its PTY from the reader thread, never
    through the main loop.
  - **Colours:** the 16 named colours (and their dim forms) map to
    `Ansi`, the 256-colour palette to `Indexed`, true colour to `Rgb`,
    and the default foreground and background to the pane's own.
    Bold, dim, italic, underline (every kind), reverse and strike map
    to attributes.
  - **Exit:** reported on alacritty's `Exit` event, after the last
    output was read. The code comes from `ChildExit`, which arrives
    before the final read. The last screen is kept, marked ended, and
    the plugin's `on_exit` runs (the job path's `JobEvent::Exit`).
  - **Kill** (the buffer closing, `ed:terminal_kill`, an unload):
    SIGHUP to the process group, then SIGKILL after 1 s unless its exit
    came. The `EventLoop` thread is detached, so the PTY's `Drop` (which
    waits for the child) runs on that thread, never the main loop. On
    quit every program gets SIGHUP.
  - **Size:** after each frame, each terminal is sized to the first pane
    showing it (`Editor::terminal_sizes`), PTY and emulator together.
  - **Luau:** `ed:terminal{cmd, cwd?, env?, title?, on_exit?}`,
    `terminal_send`, `terminal_kill` and `terminal_enter`. The send and
    kill calls work only on the plugin's own terminals. At most 8
    terminals per plugin, 32 in all.
- **The plugin (Task 8):** `plugins/terminal`, bundled and lazy.
  - `C-/` toggles a bottom dock (30%) with `path.shell()` in the start
    directory. The same shell comes back while it runs; when it exits,
    the dock and its buffer go.
  - Its panes time sequences out at 200 ms. `i`, `a` and `ret` in a
    pane's normal mode go back in.
  - `space G` opens lazygit in a float. Its pane binds `esc` locally,
    which hides `esc esc`, so lazygit gets `esc` at once.
  - Two API additions it needed: `path.shell()` (`$SHELL`, else `sh`)
    and `ed:buffer_close(buf)` for a plugin's own buffers.

## Changes from the plan

- **`terminal_send` and `terminal_kill` reuse the core's requests**
  (`TerminalInput`, `TerminalClose`) instead of new
  `PluginIoOp::{TerminalSend, TerminalKill}`. Only `PluginIoOp::Terminal`
  (the start) is new.
- **`path.shell()` and `ed:buffer_close` are new.** Without the first, a
  plugin could not know `$SHELL`. Without the second, an exited
  terminal's buffer stayed open and counted toward the cap of 8.
- **`C-7` is bound beside `C-/` and `C-_`.** The manual run under tmux
  showed that a terminal without the kitty keyboard protocol sends
  Ctrl+/ as 0x1f, which crossterm reads as `C-7`.
- **The float is the editor's usual float** (the screen less 4 columns
  and 2 rows), not 90% × 90%. A float has no size option yet.
- **The status line says `TERMINAL`** (the mode's name), not `TERM`.
- **A non-zero lazygit exit is reported** ("lazygit exited with code
  N"). Otherwise a lazygit that fails at once (as it did in the sandbox)
  would only make the float vanish.

## Review Focus results

4. **A single `esc` in a terminal:** `esc_alone_is_sent_after_the_timeout`
   (core). In lazygit's pane `esc` is sent at once
   (`space_g_opens_lazygit_float_whose_esc_goes_at_once_and_q_closes_it`,
   with a stub `lazygit` that echoes `got-esc`).
5. **A program that exits:** `shell_exit_closes_dock` (`exit` in the
   shell closes the dock and its buffer, and leaves normal mode), plus
   `exit_is_reported_after_the_last_output` (host) and
   `keys_and_sends_reach_the_program_and_exit_calls_on_exit` (`on_exit`
   gets the code).

## Tests

- Gate: `cargo fmt --all -- --check`, `cargo clippy --workspace
  --all-targets -- -D warnings` and `cargo test --workspace`: **1726
  passed, 0 failed**.
- New tests:
  - **core** (`terminal_tests.rs`): unbound keys, application cursor
    keys, `esc esc`, a lone `esc` after the timeout, abandoned prefixes
    in order, bracketed paste, a read-only buffer in normal mode, the
    mode only for terminals, close and unload ending the program, sizes
    from the pane, the per-plugin cap and `terminal_kill`, closing only
    one's own buffers. `term.rs` tests the key encodings.
  - **renderer:** `render_terminal_cells_and_cursor`,
    `render_terminal_clips_to_the_pane`.
  - **host** (`terminals_tests.rs`, on real PTYs): output reaches the
    screen with `TERM` and the plugin's env, colours and attributes and
    wide characters (an emulator without a PTY), a resize reaches the
    program (`stty size`), the cursor-position query is answered, the
    exit comes after the last output, and a kill hangs up (and SIGKILLs
    a program that ignores SIGHUP after the grace).
  - **plugins:** the `run:` grant, keys and `terminal_send` reaching the
    shell, `on_exit` with the code, `terminal_send` refused on another
    plugin's buffer, `terminal_kill` keeping the buffer, unload killing
    the program, the dock toggling with the same shell coming back
    (`C-/` and `C-_`, `esc esc`, `i`), the shell's exit closing the
    dock, and lazygit's float.

## Manual run

Release build, in tmux (110 × 32), from the repository:
- `C-/` (sent by tmux as 0x1f, read as `C-7`) opened the dock with zsh.
  `ls -1 | head -3` listed `apps`, `bench` and `Cargo.lock`.
- `esc`, a short pause, `esc` went to normal mode; `i` went back in, and
  a lone `esc` stayed in the terminal mode.
- `C-/` again hid the dock.
- `space G` showed lazygit in the float: status, files, the diff, and its
  first-run popup. `q` quit it and the float closed.

Two things came from the sandbox, not from Flash:
- lazygit crashes at once when `~/.local/state` is read-only, so it was
  run with `XDG_STATE_HOME` and `XDG_CONFIG_HOME` in a temporary
  directory. Its update check to GitHub was refused by the network
  sandbox.
- zsh printed that it could not lock its history file.

Before the `C-7` binding, `C-/` under tmux did nothing (`C-7 is not
bound`).

## Deferred minors

- Two `esc`s in one read (tmux's `send-keys Escape Escape`, or a slow
  link) parse as `A-esc` and are sent to the program. They do not leave
  the mode. A human's double tap arrives as two reads. Binding `A-esc`
  to `terminal-leave` would settle it, at the cost of programs that
  use Alt+Esc.
- No scrollback, mouse, selection, OSC 52 clipboard or colour queries
  (the 13d calls).
- A float's size cannot be set (lazygit gets the usual float frame).
- The bell is ignored.
- Each terminal is sized after a frame is drawn, so a program's first
  screen can be drawn at 80 × 24 for one frame.
