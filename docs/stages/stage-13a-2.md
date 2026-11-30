# Stage 13a-2 — I/O and the explorer

Status: **done** (2026-11-29). Built on the owner's instruction to carry
on through 13b and the stages after it without stopping at each gate.
This report is for review afterwards. Branch `stage-13a-2` (from
`stage-13a-1`), local commits, nothing pushed.

- Plan: `docs/superpowers/plans/2026-11-29-stage-13a-plugin-core-and-explorer.md`,
  Tasks 4–7. Spec: `docs/superpowers/specs/2026-11-29-plugin-platform-design.md`.
- Executed inline. How it was built: DECISIONS 155.

## Commits

| Task | Commit | What |
|---|---|---|
| T4 | `bed6be0` | Packages, `require`, manifests, lazy loading, bundled plugins, scoped grants with defaults |
| T5 | `b336e0f` | Tasks, `input` and `confirm`, buffer/save/focus/resize events, timers |
| T6 | `84600e8` | Files and opening files, through grants, on a file worker |
| T7 | `0305cb6` | The explorer on `space e` and `:plugin-panel`, as bundled plugins |

## What 13a-2 built

- **Packages** (T4): a directory with `plugin.toml` and `init.luau`.
  `require` loads the package's own modules, once each, and never
  anything outside it.
- **Bundled plugins** (T4): compiled in, and lazy until first used. A
  stub owner holds a command per manifest entry and a keys owner holds
  the manifest's keys; the keys are rebound by name after every load,
  unload or reload. `[plugins] disabled` turns one off. A user plugin of
  the same name replaces the bundled one, without its defaults.
- **Grants** (T4): `fs.read`, `fs.write` and `fs.trash` on a directory,
  `open:<dir>`, `run:<program>` (reserved), `clipboard`, and the new
  `plugins`. Only the compiled-in packages get default grants. A config
  `allow` replaces the default, so `allow = []` revokes it.
- **Tasks** (T5): `ed:task(fn)`. Inside a task, a call can wait:
  - `input` and `confirm`;
  - every `fs_*` call;
  - `open`.

  The handle a task gets stays valid across waits. Each frame resumes
  tasks for at most 2 ms together. A plugin has at most 64 live tasks
  and 32 outstanding requests. An unload or reload drops its tasks.
- **Events and timers** (T5):
  - new event kinds: `buffer`, `save`, `focus`, `resize`;
  - focus reporting on while Flash runs, off at exit, on suspend and in
    the panic hook (one `restore` does all three);
  - `ed:after` and `ed:every`, on the editor's clock.
- **Files** (T6): one worker thread with a queue of 256. Every path is
  checked against the grants on the worker:
  - the path is made absolute;
  - the parts that exist are resolved through links;
  - `..` is refused in the part that doesn't exist yet;
  - a path's last part is resolved for reading and writing contents,
    but not for renames, trashing and removal, which act on a link
    itself.

  Writes are atomic. Copies are counted first and refused into
  themselves. Trashing follows the freedesktop layout. Non-UTF-8 names
  are acted on exactly, through a `"\0raw:<hex>"` form.
- **The explorer** (T7, `space e`): about 600 lines of Luau on the public
  API only. Its keys follow the spec's table, with one exception below.
- **`:plugin-panel`** (T7): one row per plugin with its cost, grants and
  state, the VM's heap in the header, and keys to reload, unload and show
  a plugin's last error.

## Where it differs from the plan or the spec

- **`space` marks at once, so `space e` doesn't close the explorer from
  inside it.** `space` is the leader, so a pane's `space` key waited for
  the next key or the timeout. A local layer's key now hides the lower
  layers' longer sequences that start with it
  (`a_local_key_shadows_the_sequences_it_starts`). A key can't be both
  an action and a prefix without a timeout, so the explorer's own pane
  has no `space e`. `q` and `esc` close it, and `space e` toggles it from
  everywhere else.
- **A new capability, `plugins`** (load, unload, reload as the user may):
  `:plugin-panel`'s keys run as the plugin, and the 12c authority rule
  would refuse them. It is the panel's only default grant and is listed
  in its manifest.
- **`Request::PluginIo` carries files and opens only.** Input and confirm
  are prompts the editor opens itself (`PromptKind::Plugin`), so they
  need no frontend round trip.
- **Not done:**
  - **Preview highlighting:** previews are plain text.
    `ed:set_text` cannot change a buffer's language, and making a new
    buffer per preview would leak buffers.
  - **The `default-config.toml` binding:** `space e` comes from the
    manifest's keys, since the default config is applied before any
    plugin exists.
- **Not built** (they belong to later stages): `net:` and `secret:`
  grants, and `run:` beyond parsing.
- `toml` is now a dependency of `apps/flash`. It is already
  `flash-core`'s, so no new crate is added (PLAN §3.7).

## Review Focus

| Item | Test |
|---|---|
| 1. Non-UTF-8 names | `files_tests::a_non_utf8_name_is_listed_and_acted_on_exactly`, `platform_tests::an_exact_path_goes_back_exactly` |
| 2. The directory vanishes | `plugins_tests::the_directory_vanishing_under_the_explorer_is_survived` |
| 3. A tiny terminal | 13a-1 (`a_tiny_screen_hides_a_float_without_panicking`) |
| 4. Unload or reload while a task waits | `platform_tests::reload_drops_a_waiting_task` |
| 5. Pasting a directory into itself | `files_tests::copying_a_directory_into_itself_is_refused` |

## Measurements

The explorer's first frame on a directory of 1,000 entries: from the key
to the frame showing `1/1000`, on the release build, through a pty, over
10 fresh sessions (`explorer_first_frame_latency`, ignored by default).

| | p50 | p99 |
|---|---|---|
| first open (the lazy load and the VM's start included) | 15.1 ms | 15.9 ms |
| reopened in the same session | 14.2 ms | 14.8 ms |

- An earlier run read 15.2 / 18.1 ms for the first open.
- **The spec's 16 ms target is met at p50, not reliably at p99.** As the
  spec says, the number measured becomes the bound: 16 ms at p50.
- In-process, without threads or a terminal, the same open takes about
  4 ms warm and 10 ms the first time. A listing alone is about 1 ms. The
  ~10 ms between that and the pty is the main loop's round trips. It is
  not profiled yet (deferred).

**Not measured:** the standing pty benchmark with the bundled plugins
lazy. While they are lazy no VM exists, and the key path gains one
plugin key layer for `space e`, compiled once. This is not verified
against `3c46dd8`.

## Verification

- `cargo test --workspace --offline --locked`: 1,604 passed, 0 failed,
  5 ignored (the new one is the measurement above).
- `cargo clippy --workspace --all-targets --offline --locked -- -D warnings`:
  clean. `cargo fmt --all -- --check`: clean.
- pty tests:
  - `space_e_opens_the_explorer_at_the_buffers_directory` (the real
    binary: lazy load, file worker, frame);
  - `focus_reporting_is_enabled_and_restored`.
- The explorer's behaviour (create, rename, copy, cut, paste, trash,
  delete, open, split, a revoked default, a vanished directory) is
  tested through the app's `Plugins` without a terminal, in
  `plugins_tests`.

## Recorded limits

- The check-then-use race on paths (design §2). Operations do not open
  with `O_NOFOLLOW`.
- `fs_stat` and `fs_list` report a link's target's kind and size even
  when the target lies outside the grant: metadata only, never contents.
- Trash dates are UTC: the core reads no time zone.
- `[plugins] disabled` is read at startup. A config reload does not add
  or remove stubs.
- A replay runs plugin file operations live and at once, so it is exact
  only if the files are the same (design "Testing").

## Deferred minors

- Profile the explorer's first frame in the binary (about 10 ms above
  in-process).
- Preview highlighting (needs `ed:set_language` or a buffer option).
- A stub's command doc shows in the palette as the manifest's; no
  `(lazy)` mark there.
- Pastes onto an existing name fail with `exists`. There is no automatic
  `name (1)`.
