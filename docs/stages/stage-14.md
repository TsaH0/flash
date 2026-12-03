# Stage 14 — Emacs-class plugins: an agent harness, agent files, notes, mail

Status: **done** (2026-12-03). The owner asked for plugins "which emacs
has": Obsidian-like markdown, an email client, a pi or Claude Code agent
harness, and a view of the files an agent edited. They also asked for
the plugin system to be "as extensible as emacs", and for the work to go
on without stopping for approval. This report is for review afterwards.
Built on branch `stage-14` (from `stage-13c`), then replayed onto `main`
(see "On main" below). How it was built: DECISIONS 176.

## Commits

| Commit | What |
|---|---|
| `8c02b7d`, `090680e` | 14a: `reload`, `ed:append`, `time`, `ed:data_dir` |
| `53487e0` | The agent harness (`space a`), `resume_due` flushing events, `ed:refresh_segments` |
| `be1cc67` | agent-files (`space A`); script hooks get only their kinds |
| `94438e7` | notes (`space n`); `ed:off` |
| `ee32e18` | mail (`space i`, first `space m`); `ed:input(prompt, default)`; programs in the data directory |
| `5e1eb77` | `:lua`, `base64` |
| `d9b5dd5` | The agent in a real terminal; dock key hints |
| this commit | The Emacs audit, README, this report |

## What was built

### Platform (the Emacs gaps the plugins hit)

- **`reload`, `reload-force`, `reload-all`** (`revert-buffer`). The
  file's text goes in as one undoable edit of what differs, and the
  document is then saved at the file's state.
- **`ed:append(buffer, text)`** (comint). O(text) for a read-only
  buffer.
- **`time`** (`format-time-string`), in the system time zone, through
  the new `jiff` dependency.
- **`base64`.**
- **`ed:data_dir()`** (`user-emacs-directory`). A plugin's own files
  need no grant, and its programs may run there.
- **`ed:off(hook)`** (`remove-hook`).
- **`ed:refresh_segments()`** (`force-mode-line-update`).
- **`ed:input(prompt, default)`**, beside the table form.
- **`:lua <code>`** (`M-:`), the user's only.
- **Two fixes to event delivery:**
  - What timers, job callbacks and tasks emit reaches hooks at once,
    not at the next key.
  - A script's hook gets only the event kinds it named.

### Plugins

- **agent** (`space a`): a dock with the conversation.
  - The reply streams in, with one line per tool call and the turn's
    cost; `● agent` shows in the status line while it works.
  - **Backends:** Claude Code (`claude -p` in stream-json), pi
    (`--mode rpc`, checked against pi 1.7.0's published docs), or
    another plugin's backend (a service plus events).
  - A stop and the next prompt resume Claude Code's session.
  - Files the agent edited are announced (`agent:edited`,
    `agent:done`), and their open buffers reload.
- **agent-files** (`space A`): the files agents edited, with diffs
  against their content before.
  - Signs in their buffers, `✎ agent` on the status line, and revert.
  - Fed by the agent's events, and by a log that a Claude Code hook
    outside Flash can append to.
- **notes** (`space n`): Obsidian-style markdown.
  - Styling on screen; `g f` follows `[[links]]` and makes missing
    notes.
  - Backlinks, tags, daily notes, link insertion and task toggling.
  - A rendered reading view that follows edits.
- **mail** (`space i`, for inbox): notmuch.
  - Search, threads, and tags for unread, archive, flagged and deleted.
  - Compose, reply and reply-all in a draft with a read-only separator,
    sent through `sendmail` or `msmtp`.

## Where it differs from what was asked, or from earlier decisions

- **Mail goes through notmuch, not IMAP.** Emacs's own mail readers
  (notmuch.el, mu4e) work this way, and notmuch with `mbsync` is the
  setup those users have. (13d's `ed:http` came on another branch.)
  The backend is one module, so another (himalaya) is one more file.
- **The agent harness drives the agents' CLIs**, as Emacs's
  agent-shell and claude-code.el do. It does not call a model API
  itself.
- **No default grants for the four plugins** (the owner's rule: only the
  explorer and git have defaults). Each refusal says which line to add,
  and the README and reference give them.
- **Hidden ranges (conceal) are still not built.** notes dims markup
  instead of hiding it, and the rendered reading view stands in for
  Obsidian's live preview. Plugin completion sources are not built
  either; notes inserts links through a picker.
- **The core's whole-batch hook delivery (DECISIONS 031) is unchanged.**
  The per-kind filtering is in the Luau adapter only.
- **Docks have no footer** (13a). The three new docks put their key
  hints in the header.

## Verification

- `cargo test --workspace --locked --no-fail-fast` (with
  `rust_analyzer_diagnostics_hover_and_definition` skipped: no
  rust-analyzer here): 1,685 passed, 2 failed, 5 ignored. Both failures
  (`save_…_read_only_directory…`) fail before this stage too: the tests
  run as root.
- clippy (`-D warnings`) and fmt: clean.
- **The agent:**
  - A fake Claude Code end to end: the reply streamed once, tool lines,
    a failed tool, the edit reloaded, a stop mid-turn, `--resume` on the
    restart, and the exact stdin record.
  - Its prompt; a plugin backend; both protocols' decoding.
  - A real terminal (pty): the dock, the prompt, the turn, the reload
    and agent-files' sign.
  - Checked by hand: the real `claude` 2.1.334 prints the init,
    assistant and result records the decoder reads.
- **agent-files:** the agent's edit listed with counts, signed, diffed
  against the buffer's earlier text, and reverted; logged edits read.
- **notes:** the markdown module; styling, `g f` (existing note,
  missing note, beneath), backlinks; tasks, tags, the reading view
  following edits, the daily note.
- **mail** (fake notmuch with canned JSON, fake sendmail): the list, the
  thread (HTML-only and attachment), read, reply-all addresses, the
  read-only separator, the sent message's headers, the tags; no
  recipient refused, a non-ASCII subject encoded.
- **Platform:** reload (one undoable edit, unsaved changes kept unless
  forced, `reload-all`, by path); `time`; `append`; the data directory
  (and that nothing is made until used: a bug in its first commit,
  found by the explorer's tests); `ed:off`; hooks get their kinds;
  `:lua`; `base64` (against Python's).
- **Bugs found and fixed by these tests:**
  - **Hooks:** a `plugin` hook was handed selection events.
  - **Input:** `ed:input` was called with a string by three plugins.
  - **notes:** a link inside a code fence counted as a link.
  - **notes:** links were styled before the vault was indexed.
  - **agent:** a stopped process's late exit looked like a crash of the
    next turn.
  - **agent:** the output callbacks ran past the 1 ms hook budget.
  - **Data directory:** it was made eagerly, littering
    `~/.local/share`.
  - **Docks:** key hints in the footer never showed.

## Visual review (after the first report)

The real binary ran in a pty with a fake Claude Code, notmuch and
sendmail and a sample vault. Each screen was captured with a terminal
emulator (pyte) and looked at. That found, and these fixes address:

- **`ed:path` was relative** for a file opened by a relative path, so
  the agent's absolute paths matched no buffer: no reload, no sign. It
  is now always absolute (resolved from the working directory).
- **A reply's draft opened under the mail float** (a float covers a
  dock). The float now closes while a draft is open and comes back
  after.
- **`space n f` said "no notes"** while the load's index was still
  walking (a second walk returned early). Each walk now finishes and
  replaces the index whole. The picker also previews each note.
- **Readability:**
  - tool lines show paths relative to the project, with a `▸` (the gear
    glyph fell back to another character);
  - the dock wraps long replies;
  - agent-files' diff header is relative;
  - the reading view shows a missing note's link in red, and the table
    separator in the table's colour.

## Deferred minors

- notes reads every note for backlinks and tags, one file read per note
  (a cache keyed by mtime would help large vaults).
- mail shows the newest 200 threads (`mail-limit`) and does not page;
  sent mail is not stored (notmuch's `insert` would).
- agent-files learns a file's content before from git's index only
  for files not open when first edited. An edit to a file neither open
  nor tracked has no diff.
- pi's backend is checked against its docs, not a running pi (none
  here).
- A service cannot wait. External mail backends are modules, and the
  agent's external backends answer through events.
- agent-files polls its log each second; 13d's `ed:watch` would do
  it without the poll.
- The rest of the Emacs gaps are listed in
  `docs/reference/emacs-parity.md`: conceal and inline text, completion
  sources, idle timers, a debugger, saved state, and registers.

## On main (2026-12-03)

`main` already held Stage 13c as rewritten commits, then 13d (network,
secrets, watching, themes, terminals) and 13e (the remaining Neovim
plugins, the GPU window). A merge of `stage-14` would have brought 13c in
twice, with 33 conflicts. Instead, Stage 14's ten commits were replayed
onto `main`, each conflict resolved against main's code, plus one commit
for what follows.

- **Two fixes on both sides:**
  - `resume_due` flushing events: 13e did it too; 13e's is kept.
  - `run_beneath`: 13e's review runs an override's pass-through as its
    caller. notes' `g f` off a link had run the editor's `goto-file` as
    notes, refused without an `open` grant; it now works, and its test
    expects the file under the cursor.
- **Mail moved to `space i`** (`space I` composes): CP held `space m`
  as a prefix then. After stage-13e's merge, CP is under `space c p` and
  `space m` toggles comments (DECISIONS 173); mail stays on `space i`.
- **DECISIONS 176** (was 168; renumbered after stage-13e's 167–175 when that branch was merged, 2026-12-03).
- **Theme scopes:** the agent, notes and mail scopes follow 13e's
  rainbow ones.
- **The GUI:** `apps/flash-gui` uses the same plugin host, bundled
  plugins, I/O worker (so `reload`) and cell grid, so the four plugins
  work in it as in the terminal.
- **Tests on main** (after the review's fixes): 1,876 passed, 5 failed,
  5 ignored (rust-analyzer's test skipped: not installed here). All five
  are main's own:
  - CP's failed save and the `C-/` shell fail on `main` before the
    replay too;
  - two read-only-directory saves fail because tests run as root;
  - `a_watch_calls_its_function_with_the_batch` is timing-dependent
    under a full run (it passes alone). The unmerged stage-13e branch
    fixes it (`a695741`).

## Code review on main (2026-12-03)

A review of everything this brings to `main` (`origin/main..HEAD`, at
high effort) found ten issues. Eight are fixed, each with a test that
fails without its fix where a test could show it:

- **reload** kept the buffer's old BOM and line ending, so the next save
  wrote back what the file no longer had. It now takes the file's.
- **mail:**
  - sendmail ran without `-i`, so a line of only `.` ended the message
    early (now `-t -i`; msmtp ignores `-i`);
  - a draft starting with its separator read its whole text as headers;
  - the thread list cut long names one byte short, splitting a
    multibyte character;
  - non-ASCII display names in From, To and Cc went out as raw 8-bit,
    and a long subject as one encoded word over 75 characters. Names
    are now encoded words, and words are split at 45 bytes of whole
    characters.
- **agent:** what came while the dock was closed lost its styling when
  the dock opened.
- **agent-files:**
  - a revert left the file's signs;
  - closing the float while a poll read files stopped polling for the
    rest of the session. `draw` now checks the float after its reads,
    and the poll's flag is cleared even if it fails.
- **Doc comments:** three new items had been put under another item's
  comment (`Request::Reload`, `unsubscribe_as`, `Host::eval`).

Not changed: "a document no view shows is not reloaded". Every file
document is opened into a view, and views are only dropped with their
document, so a file document always has one.

## Review rounds 2–4 (cloud session, 2026-12-03)

Three more review rounds on main (`b5b8e05`, `96ea8c3`, `03e6734`). Each
fix has a test that fails without it, except one mail fix, whose test
came in round 5.

- **Agent:**
  - a prompt written to a process that then exited unread is sent again
    to a new process, once;
  - stopping a turn and asking again could end the new turn early; a
    stop's late "done" is now dropped, and each stop has its own
    timeout (a timeout kills pi and sends what was asked meanwhile);
  - prompts queued while the process died were stranded; they go to the
    next process (not if it could not start);
  - switching to another backend lost Claude Code's conversation;
    sessions are kept per backend, and Claude Code resumes only its own;
  - ask-selection sends exactly the selection, its last line counted
    from its last character's start; a CRLF cursor is a cursor.
- **Notes:** the block cursor's character is found at its start (a
  multibyte character's middle is no offset); code fences are counted
  across views and above the screen (cached per revision, dropped when a
  view closes); styling moved out of the 1 ms hook; the first MiB of a
  large note is cut at a character.
- **Mail:** a separator on the draft's last line; one send at a time;
  the cursor kept within the draft; a send finishing late no longer
  closes a draft opened since.
- **agent-files:** the diff's errors are shown; a revert keeps the
  file's BOM and says what a git-index revert loses.
- **Core:** reload works for a document whose view was closed; a
  plugin's save of its own document by another spelling of its path is
  allowed.
- **New plugin function:** `ed:move_graphemes(v, offset, count)`, so
  plugins step over whole emoji and accented characters instead of
  guessing from bytes (notes, the agent).
- **Soak tests:** each plugin's dock, list and editing cycled 200 times
  leaves the VM's memory and the editor's views, documents, marks and
  slots flat. A planted leak was caught.

## The performance patch (`fb3e43f`)

The owner's "fastest counterparts" patch, applied (its HTML-escaped and
stripped generics repaired) with two fixes: width's fast paths cover
printable ASCII and tabs only (`\r` had measured as one cell), and
search skips a file's BOM. It brought:

- parallel global search and file-picker walk; files searched as bytes;
- rio-vt in place of alacritty_terminal for terminal panes (no
  scrollback, as before), screens refreshed from damaged rows;
- FxHashMap, mimalloc, sonic-rs for LSP and plugin JSON, and the GUI
  skipping the upload of an unchanged frame;
- `target-cpu=native` for every build (removed in round 5).

## Review round 5 and the merge (local, 2026-12-03)

The fifth round, cut off in the cloud session, done here: the
performance patch and the stage-13e merge.

- **stage-13e merged** (`164244f`): its 9 commits (DECISIONS 167–175)
  were not on main. The conflicts were additions on both sides; Stage
  14's DECISIONS entry became 176. One bug existed only in the merge:
  a reload asked before a `:cd` was dropped when it came back (the
  document's path had been anchored meanwhile); fixed, with a test.
- **Search and the file picker list in a fixed order again**
  (`c3c7d94`, DECISIONS 177): the patch made both list in whatever
  order their threads found things, so the picker's list and fuzzy ties
  changed between openings, results of different files interleaved, and
  a search cut at 100,000 kept an arbitrary set. Both still run in
  parallel.
- **A finished walk cancelled its search:** dropping a `ParallelWalk`
  set the caller's cancel flag. Harmless in the picker as it was, but
  it would have cancelled any search sharing the flag; the walk has its
  own flag now (with a test).
- **Portable builds** (`ec143a4`): `.cargo/config.toml` with
  `target-cpu=native` is gone; measured, it made nothing faster.
- **Tests added where the cloud rounds had none:** the late mail send
  (fails with the fix reverted); deeply nested JSON (sonic-rs refuses
  nesting past 128 as serde_json did, so a hostile reply stays off the
  stack).
- **An environment-dependent test fixed:** the agent's fake logged its
  stdin with `echo`, which turns JSON's `\n` into line breaks under
  dash but not bash, so `asking_about_a_selection_…` passed only where
  `/bin/sh` is dash.
- **Checked, not changed:** the width fast path (the layout property
  test covers it); the GUI's skipped upload (buffers are only remade
  when the instance counts grow, which changes the digest); sonic-rs on
  LSP messages; rio-vt's environment and child handling; stage-13e did
  not touch `terminals.rs`, so rio-vt and 13e's panes did not collide.
- **Seen, not fixed:** while a terminal prints fast, the main thread
  spends most of its time in `Terminals::refresh` (618 of 621 ms for
  64 MB before the patch, 532 of 539 after). Both terminal libraries do;
  worth a look if typing lags during heavy output.

### Measurements

Release builds, `fb3e43f^` against `fb3e43f`, both without stage-13e,
through the same public API; medians of 5 interleaved runs (ms) on an
i7-1355U (12 threads). The large tree is the cargo registry's sources
(84,382 files, 2.2 GB); the small one is this repository (583 files).

| case | before | patch | patch, generic CPU | now |
|---|---|---|---|---|
| file walk, small | 3.8 | 4.3 | 4.9 | 4.2 |
| file walk, large | 206 | 66 | 76 | 93 (sorted) |
| search, rare word, large | 1866 | 205 | 193 | 315 |
| search, `unsafe` (100,000 cap), large | 1069 | 133 | 132 | 195 |
| search, `fn`, small | 30 | 21 | 15 | 10 |
| terminal, `cat` of 64 MB of ANSI text | 621 | 539 | 546 | — |

"now" is the ordered search and sorted walk, generic CPU. A walk run
varies a lot (54–152 ms for the patch), so native against generic is
within noise. rio-vt drew the same output 13% faster with 2.6× fewer
refreshes (265 against 705). The ordered search's first result waits
for the walk (84 ms on the large tree); before the patch it came at
7 ms, but the whole search took 1 s.

### Tests

`cargo test --workspace --offline --no-fail-fast`: 1,981 passed,
0 failed, 5 ignored, as a non-root user. clippy (`-D warnings`) and fmt
clean. Under a deliberately starved machine (two other test suites at
once), plugin tests that run against the VM's wall-clock budget fail
("ran past its time budget"); they pass in a normal run.

