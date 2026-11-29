# Stage 13d — Terminal pane, network, secrets, watching, themes: Design and Plan

> **For agentic workers:** REQUIRED SUB-SKILL: superpowers:executing-plans
> (the owner works natively, no subagents). Steps use `- [ ]`.

> The owner asked on 2026-11-29 for 13d before the remaining plugins, and
> on how to build it said "do whatever is faster": the system `curl` for
> HTTP, inotify through `rustix` (already in the tree) for watching, and
> `alacritty_terminal` for the terminal. The rest of this design was
> written without the owner's review, under the standing "continue
> without gate stops" (DECISIONS 157 onwards). Each *(call)* is one the
> owner may want to revisit. Each half ends in a stage report and a
> DECISIONS entry.

**Goal:** what Snacks' lazygit and terminal, cptui's OCR request, and
Noctalia's live colors need, as plugin API; plus the bundled plugins
that use it (a terminal, lazygit, Noctalia).

**Spec:** `docs/superpowers/specs/2026-11-29-plugin-platform-design.md`
§16 (outline) and the Neovim table there.

**Architecture:** the core stays free of I/O. Secrets, HTTP and watches
are `PluginIoOp`s served by the app (as files and programs are). A
terminal's emulator and PTY live in the app; the core holds only a
screen snapshot per terminal buffer, which the renderer draws, and a
`terminal` mode whose unbound keys become bytes for the program.

**Tech stack:** Rust 2024, mlua (Luau), `rustix` (inotify), the system
`curl`, `alacritty_terminal` 0.26.0 (new; MSRV 1.85, all of its
dependencies already cached).

DECISIONS continue at **161**. Branch `stage-13d`, from `stage-13c`.

## Global constraints (as 13a–13c)

- No Luau and no I/O on the per-key path of ordinary typing.
- Every new registration (watch, terminal, theme layer) is owned and
  removed with its owner; an unload kills its terminals.
- A secret's value is never written to a trace, a message, an error, a
  log, `:plugin-panel` or a program's argument list.
- New dependency: `alacritty_terminal = "=0.26.0"` (app crate only),
  listed in the 13d-2 report with the reason (PLAN §3 rule 7).
- Rust minimum stays 1.89.

## Review Focus

1. **A secret leaking:** an `Authorization` header must not appear in
   `/proc/<pid>/cmdline` of `curl`, nor in an error string. Test: the
   argument list `http::command()` builds never contains a header value.
2. **A redirect to an ungranted host:** `curl` never follows redirects;
   a 3xx comes back to the plugin. Test: `--max-redirs 0` and no `-L`
   in the arguments, and a 302 parsed as status 302.
3. **A burst of file events** (an editor's atomic save: create, rename,
   delete) must reach the plugin as one batch, not one call per event.
   Test: three events in one inotify read give one callback.
4. **A single `esc` in a terminal** (lazygit's back key) must reach the
   program after the sequence timeout, not be swallowed by the `esc esc`
   prefix. Test: `esc`, then the timeout, sends `\x1b`.
5. **A terminal whose program exits** must not leave a dead pane with
   keys going nowhere: its `on_exit` runs and the terminal plugin closes
   the panel. Test: `exit` in the shell closes the dock.

## Design

### D1. Secrets *(13d-1)*

- **Config:** `[secrets] <name> = { env = "VAR" }` or
  `{ file = "~/path" }` (the first line of the file, trimmed). Names are
  `[a-z0-9-]+`. Values never live in the config *(call: no inline
  values, so `config.toml` stays shareable)*.
- **Grant:** `secret:<name>`. No default grants it.
- **Luau:** `ed:secret(name)` in a task → the string, or nil and why
  (`"not configured"`, `"unset"`, `"unreadable"`). The app reads the
  environment or the file at call time; the core sees only the op and
  passes the answer to the task. The answer is not recorded in traces
  (a replay answers `nil, "replay"`).

### D2. HTTP through `curl` *(13d-1)*

- **Luau:** `ed:http{url, method?, headers?, body?, timeout_ms?,
  max_bytes?}` in a task → `{status, headers = {lowercased name =
  value}, body}`, or nil and why. Method defaults to `GET` (`POST` with
  a body); timeout 30 s (at most 10 min); the body at most 8 MiB out and
  `max_bytes` (default 8 MiB, at most 64 MiB) back.
- **Grant:** `net:<host>` (exact host, lowercased; `net:*.example.com`
  matches subdomains only). The URL's scheme must be `https`, or `http`
  for `localhost`/`127.0.0.1`/`::1` only *(call)*. The host check is on
  the URL Rust parsed, and the same URL goes to curl.
- **The program:** the app runs `curl` found on `PATH` (`run:` grants do
  not apply; `net:` is the grant). Arguments are fixed:
  `-q -sS --proto =http,https --max-redirs 0 --max-time <s> -D - -o -
  -K -`. Everything request-specific (url, method, headers, the body as
  `data-binary`) goes in the config read from stdin, quoted with curl's
  escapes (`\\`, `\"`, `\t`, `\n`, `\r`); a body or header with a NUL
  byte is refused. So no secret is ever an argument.
- **The answer:** stdout is header blocks then the body; `1xx` blocks
  are skipped; the last block's status line gives `status`. A non-zero
  curl exit gives `nil, "http: <curl's stderr first line>"` (curl's
  stderr never holds header values with `-sS`). No curl: `nil, "http:
  needs curl on PATH"`.
- Runs on the existing `Procs` threads (`MAX_LIVE`, per-plugin caps,
  unload kills).

### D3. File watching *(13d-1)*

- **Luau:** `ed:watch(path, fn(ed, events))` → Watch; `w:cancel()`.
  `path` is a file or directory (not recursive) under an `fs.read`
  grant; a file is watched through its directory, filtered to its name,
  so atomic saves (rename over) are seen *(call)*. Events:
  `{path, kind = "change" | "create" | "remove"}` (a rename's two ends
  are a `remove` and a `create`). At most 64 watches per plugin.
- **Batching:** the watcher thread reads all pending inotify events and
  sends one batch per watch per read; the host calls `fn` once per
  batch. A plugin debounces with `ed:after`.
- **Thread:** one app thread (`apps/flash/src/watch.rs`) owns the
  inotify fd and a wake pipe, `poll`s both; add/remove arrive over a
  channel and the pipe. Overflow (`IN_Q_OVERFLOW`) sends
  `{kind = "overflow"}` to every watch.
- **No watcher** (replay, a test without one, inotify refused): `watch`
  returns nil and why. The `focus-gained` event stays the fallback, as
  in the owner's `theme.lua`.

### D4. A plugin theme layer *(13d-1)*

- `Theme` gets a third layer kind: one map per plugin owner, between
  the defaults and the user's config: **user > plugins (later load
  wins) > defaults** *(call: the user's own `[theme]` keeps the last
  word)*.
- **Luau:** `ed:theme(styles)` replaces the calling plugin's layer;
  `styles` maps scope names to `"bold italic"` or `{fg?, bg?,
  modifiers?}` exactly as the config's `[theme]` (the same parser,
  `Style::from_toml` behind a value-model adapter; unknown `ui.*`
  scopes refused). `ed:theme(nil)` or `{}` clears it. An unload clears
  it. Returns the number of scopes set. No grant *(call: colours are
  harmless)*.
- A change resolves `UiStyles` once and invalidates the renderer's
  frame (all cells redrawn).

### D5. Noctalia *(13d-1)*

A package `plugins/noctalia/` (not bundled: it is the owner's own
setup; `init.luau` loads it with `ed:load_plugin`) *(call)*. It reads
the palette file (option `noctalia-palette`, default
`~/.config/nvim/lua/noctalia/palette.lua`, lines `key = "#rrggbb",`),
maps the palette onto Flash's scopes as `colors/noctalia.lua` does for
Neovim's groups (ui, syntax, signs, diagnostics), watches the palette's
directory, and reapplies 150 ms after the last event and on
`focus-gained`; a palette mid-write (a key missing or malformed) keeps
the last good colours. `:noctalia-reload` forces it.

### D6. Terminal screens in the core *(13d-2)*

- A terminal is a pathless, read-only, plugin-owned buffer whose
  document carries a `TermScreen`: `cols × rows` cells
  (`{symbol: CompactString, style: Style, wide: bool}`), the cursor
  (`Option<(u16, u16)>`, hidden when the program hides it), a title, and
  whether the program exited. The app replaces it whole when the
  emulator has new output (at most once per frame).
- **Rendering:** a view of such a document draws the screen into its
  rectangle (top-left aligned, clipped, the rest blank) with no gutter,
  signs or selections; the focused terminal in `terminal` mode puts the
  real cursor at the screen's cursor.
- **Size:** after layout the app compares each terminal view's
  rectangle with its PTY's size and resizes both PTY and emulator on a
  change (one size per terminal: its first visible view's).

### D7. The `terminal` mode *(13d-2)*

- A built-in mode (`ModeId::TERMINAL`), entered by focusing a terminal
  pane (`panel_focus` or `ed:terminal_enter(v)`), with a flag
  `terminal_unbound`: an unbound key is encoded to bytes
  (`flash_core::term_keys::encode(KeyEvent) -> Option<SmallVec<[u8;
  8]>>`, xterm encoding: chars as UTF-8, `C-a`..`C-z` as 1..26, alt as
  an `ESC` prefix, arrows/home/end/page/F-keys as `CSI`/`SS3`
  sequences, enter `\r`, backspace `\x7f`, tab `\t`) and queued for the
  app (`Editor::take_terminal_input() -> Vec<(DocumentId, Vec<u8>)>`).
  A paste is sent bracketed if the program asked for it, else as is.
- **Abandoned prefixes:** in `terminal` mode, keys of a pending
  sequence that ends unbound (not continued, or timed out) are sent
  first, in order, then the key. So `esc` alone reaches the program
  after the timeout.
- **Default keys** (`default-config.toml`): `terminal` mode `esc esc`
  → `terminal-leave` (to normal mode in the same pane: the screen stays,
  normal keys act on the editor; `i`/`a`/`ret` in a terminal pane's
  normal mode go back in through the terminal plugin's local layer)
  *(call: as the owner's Neovim `<Esc><Esc>`)*. The terminal plugin
  sets its panes' `sequence-timeout-ms` to 200, as Snacks.
- **Mode name** shown in the status line: `TERM`.

### D8. The terminal host and API *(13d-2)*

- **App** (`apps/flash/src/terminals.rs`): per terminal, an
  `alacritty_terminal::Term` behind its `FairMutex`, a `tty::Pty` and
  its `EventLoop` thread; the listener forwards `Wakeup`, `PtyWrite`
  (answered back to the PTY), `Title` and `ChildExit` to the main loop.
  On `Wakeup` the main loop snapshots the visible grid (colours mapped
  to `theme::Color`: named → `Ansi`, indexed → `Indexed`, spec → `Rgb`;
  bold/italic/underline/reverse/dim → attributes) into the core.
- **Luau:** `ed:terminal{cmd, cwd?, env?, title?, on_exit?}` →
  Buffer: starts `cmd` (a `run:<program>` grant, checked by
  `procs::check`) in a PTY, `TERM=xterm-256color`. `on_exit(ed, code)`
  after the program ends. `ed:terminal_send(buf, text)` writes to it;
  `ed:terminal_kill(buf)`; `ed:terminal_enter(v)` focuses `v` in
  terminal mode. At most 8 terminals per plugin, 32 in all.
- **Unload / close:** an unload kills its terminals (SIGHUP to the
  group, then SIGKILL after 1 s); closing the buffer kills its program.
- **Not in 13d** *(calls)*: mouse reporting, scrollback browsing and
  selection in the terminal (normal mode shows the live screen only),
  inline images, a user-level `:terminal` command without a plugin.

### D9. The bundled `terminal` plugin *(13d-2)*

- `C-/` (and `C-_`, which many terminals send for it) in normal and
  terminal modes: toggle a bottom dock (30%) with `$SHELL` (else
  `/bin/sh`) in the start directory; the same shell comes back while it
  runs; when it exits the dock closes.
- `space G`: lazygit in a float (90% × 90%), its pane-local layer binds
  `esc` to send `\x1b` at once (so lazygit keeps its own `esc`); `q` in
  lazygit exits it and the float closes *(call: `space g` is the git
  panel, so lazygit is `space G`)*.
- Default grants: `run:$SHELL`'s resolution is not a fixed name, so
  the plugin's defaults are `run:sh`, `run:bash`, `run:zsh`,
  `run:fish`, `run:lazygit` *(call)*.

## File structure

| File | Change |
|---|---|
| `crates/flash-core/src/editor/plugin_state.rs` | `Capability::{Net, Secret}`, parse/name |
| `crates/flash-core/src/editor/commands.rs` | `PluginIoOp::{Secret, Http, Watch, Unwatch}`, `IoAnswer::{Secret, Http}` |
| `crates/flash-core/src/netjob.rs` (new) | `HttpJob`, `HttpResponse`, `check_url(url, grants)` (pure) |
| `crates/flash-core/src/theme.rs` | plugin layers |
| `crates/flash-core/src/editor/config.rs` | `[secrets]` table, kept as `SecretSource` per name |
| `crates/flash-core/src/term.rs` (new) | `TermScreen`, `TermCell` |
| `crates/flash-core/src/term_keys.rs` (new) | `encode` |
| `crates/flash-core/src/editor/terminal.rs` (new) | screens per document, the mode, input queue |
| `crates/flash-term/src/render.rs` | `draw_terminal` |
| `crates/flash-plugin/src/api.rs`, `tasks.rs`, `boundary.rs` | the Luau calls; Watch userdata |
| `apps/flash/src/http.rs` (new) | curl command, config quoting, response parse |
| `apps/flash/src/watch.rs` (new) | the inotify thread |
| `apps/flash/src/terminals.rs` (new) | alacritty host |
| `apps/flash/src/plugins.rs`, `main.rs` | serving the ops, the new messages |
| `plugins/noctalia/`, `plugins/terminal/` (new) | the plugins |
| `docs/reference/plugins.md`, `docs/DECISIONS.md`, `docs/stages/stage-13d-{1,2}.md` | docs |

---

## 13d-1: secrets, HTTP, watching, themes

### Task 1: Secrets

**Files:** `plugin_state.rs`, `config.rs`, `commands.rs`, `api.rs`,
`apps/flash/src/plugins.rs`; tests in `crates/flash-core/src/editor/
config` tests, `apps/flash/src/plugins_tests.rs`.

**Interfaces — produces:**
- `Capability::Secret { name: String }` (`secret:<name>`),
  `Capability::Net { host: String }` (`net:<host>`, used in Task 2).
- `pub enum SecretSource { Env(String), File(GrantDir-like path string) }`;
  `Editor::secret_source(&self, name) -> Option<&SecretSource>`.
- `PluginIoOp::Secret { name: String }`; `IoAnswer::Secret(Result<String, String>)`.
- `apps::plugins::read_secret(src: &SecretSource, env: impl Fn(&str) -> Option<String>, home: &Path) -> Result<String, String>`.

- [ ] Tests first: `config_secrets_parse` (env and file forms; an
  inline `value` key refused with `"secrets.x: expected env or file"`;
  a bad name refused); `secret_needs_grant` (`nil, "plugin p may not
  read secret x: add \"secret:x\" to [plugins.p] allow"`);
  `secret_from_env`, `secret_from_file_first_line`, `secret_unset`;
  `secret_never_in_trace` (a recorded session's trace has no value).
- [ ] Implement; run `cargo test -p flash-core -p flash-app secret`.
- [ ] Commit `Secrets for plugins: [secrets] names an env var or a file, secret:<name> grants it`.

### Task 2: HTTP through curl

**Files:** `crates/flash-core/src/netjob.rs`, `api.rs`,
`apps/flash/src/http.rs`, `plugins.rs`; tests `apps/flash/src/http.rs`
(`#[cfg(test)]`), `plugins_tests.rs`.

**Interfaces — produces:**
- `netjob::HttpJob { url, method, headers: Vec<(String, String)>, body: Option<Vec<u8>>, timeout: Duration, max_bytes: usize }`
- `netjob::check_url(url: &str, grants: &[Capability]) -> Result<String /*host*/, String>`
- `http::args(timeout: Duration) -> Vec<String>`; `http::config(job: &HttpJob) -> Result<String, String>`; `http::parse(stdout: &[u8]) -> Result<HttpResponse, String>`
- `IoAnswer::Http(Result<HttpResponse, String>)`, `HttpResponse { status: u16, headers: Vec<(String, String)>, body: Vec<u8> }`.

- [ ] Tests first: `url_needs_net_grant`, `url_wildcard_subdomain_only`
  (`*.example.com` matches `a.example.com`, not `example.com`),
  `http_scheme_only_for_localhost`, `args_never_follow_redirects`
  (`--max-redirs 0`, no `-L`), `config_quotes_and_refuses_nul`,
  `headers_not_in_args` (Review Focus 1), `parse_skips_100_continue`,
  `parse_redirect_status` (302), `http_end_to_end` (a `python3 -m
  http.server`-style one-shot listener on `127.0.0.1` from the test,
  skipped without python3 or curl).
- [ ] Implement; run `cargo test -p flash-app http`.
- [ ] Commit `HTTP for plugins: ed:http through curl, net:<host> grants, no redirects followed`.

### Task 3: File watching

**Files:** `apps/flash/src/watch.rs` (new), `commands.rs`, `api.rs`,
`tasks.rs`/`boundary.rs` (Watch userdata), `plugins.rs`, `main.rs`
(`Msg::Watch`).

**Interfaces — produces:**
- `watch::Watcher::spawn(deliver: impl FnMut(Owner, u64, Vec<WatchEvent>) -> bool + Send + 'static) -> io::Result<Watcher>`; `add(owner, id, path: PathBuf, file: Option<OsString>) -> Result<(), String>`; `remove(id)`; `remove_owner(owner)`.
- `flash_core::WatchEvent { path: String, kind: WatchKind }`, `WatchKind::{Change, Create, Remove, Overflow}`.
- `Host::watch_event(owner, id, events)` calls the plugin's function once.

- [ ] Tests first: `watch_needs_fs_read`, `watch_file_sees_atomic_save`
  (write tmp + rename over → one batch containing `create` or `change`
  for the file's path), `burst_is_one_batch` (Review Focus 3),
  `cancel_stops_events`, `unload_removes_watches`, `watch_limit_64`.
- [ ] Implement; run `cargo test -p flash-app watch`.
- [ ] Commit `File watching for plugins: ed:watch on inotify, one batch per read`.

### Task 4: The plugin theme layer

**Files:** `theme.rs`, `editor/config.rs` (share the scope check),
`api.rs`; tests in `theme.rs`, `crates/flash-plugin/src/platform_tests.rs`.

**Interfaces — produces:** `Theme::set_plugin_layer(&mut self, owner: Owner, styles: BTreeMap<String, Style>)` (empty removes), `Editor::set_plugin_theme(owner, styles) -> Effects` (sets `Effects::redraw_all`), called on unload with an empty map.

- [ ] Tests first: `user_beats_plugin_beats_default`,
  `later_plugin_wins`, `unload_clears_layer`, `unknown_ui_scope_refused`,
  `theme_from_luau` (`ed:theme{["ui.text"] = {fg = "#112233"}}` → the
  resolved `ui.text.fg` is `Rgb(0x11, 0x22, 0x33)`).
- [ ] Implement; run `cargo test -p flash-core theme && cargo test -p flash-plugin theme`.
- [ ] Commit `A theme layer per plugin: ed:theme, under the user's own [theme]`.

### Task 5: Noctalia, docs, the 13d-1 report

**Files:** `plugins/noctalia/{plugin.toml,init.luau,palette.luau}`,
`docs/reference/plugins.md`, `docs/stages/stage-13d-1.md`,
`docs/DECISIONS.md` (161).

- [ ] Tests first (`plugins_tests.rs`): `noctalia_applies_palette`
  (a temp palette file → `ui.text` fg/bg from `fg`/`bg`),
  `noctalia_keeps_last_good_on_partial_write`,
  `noctalia_reapplies_after_change` (watch event then the 150 ms timer).
- [ ] Implement the package; document `ed:secret`, `ed:http`,
  `ed:watch`, `ed:theme`, the `net:` and `secret:` grants, `[secrets]`.
- [ ] Gate: `cargo fmt --all -- --check`, `cargo clippy --workspace
  --all-targets -- -D warnings`, `cargo test --workspace`.
- [ ] Report and DECISIONS 161; commit `docs: Stage 13d-1 report and DECISIONS 161`.

## 13d-2: the terminal pane

### Task 6: Screens, the mode, keys, drawing (core and renderer)

**Files:** `crates/flash-core/src/term.rs`, `term_keys.rs`,
`editor/terminal.rs`, `editor/mode.rs` (`TERMINAL`, flag
`terminal_unbound`), `editor/mod.rs` (`unbound` and the abandoned-prefix
path, `fire_prefix`), `default-config.toml` (`terminal` mode `esc esc`),
`crates/flash-term/src/render.rs`; tests `editor/terminal_tests.rs`,
`render/tests.rs`.

**Interfaces — produces:**
- `TermScreen { cols: u16, rows: u16, cells: Vec<TermCell>, cursor: Option<(u16, u16)>, title: String, exited: bool, bracketed_paste: bool }`, `TermCell { symbol: CompactString, style: Style, wide: bool }`.
- `Editor::new_terminal_buffer(owner, title) -> DocumentId`; `set_terminal_screen(doc, TermScreen) -> Effects`; `terminal_screen(doc) -> Option<&TermScreen>`; `take_terminal_input() -> Vec<(DocumentId, Vec<u8>)>`; `terminal_views() -> impl Iterator<Item = (ViewId, DocumentId, Rect)>`.
- `term_keys::encode(KeyEvent) -> Option<SmallVec<[u8; 8]>>`.

- [ ] Tests first: `encode_table` (a, `C-c` → 3, `A-x` → `\x1bx`,
  up → `\x1b[A`, F5 → `\x1b[15~`, enter → `\r`, backspace → `\x7f`),
  `unbound_key_goes_to_terminal`, `esc_alone_sent_after_timeout`
  (Review Focus 4), `esc_esc_leaves_terminal_mode`,
  `abandoned_prefix_keys_sent_in_order`, `paste_bracketed_when_asked`,
  `typing_in_normal_mode_does_not_edit_terminal` (read-only),
  `render_terminal_cells_and_cursor`, `render_terminal_clips_to_rect`.
- [ ] Implement; run `cargo test -p flash-core terminal && cargo test -p flash-term terminal`.
- [ ] Commit `Terminal screens in the core: a terminal mode whose unbound keys go to the program`.

### Task 7: The terminal host and its Luau API

**Files:** `apps/flash/Cargo.toml` and workspace `Cargo.toml`
(`alacritty_terminal = "=0.26.0"`), `apps/flash/src/terminals.rs`,
`main.rs` (`Msg::Term`), `plugins.rs`, `commands.rs`
(`PluginIoOp::{Terminal, TerminalSend, TerminalKill}`), `api.rs`; tests
in `terminals.rs` (`#[cfg(test)]`) and `plugins_tests.rs`.

**Interfaces — produces:** `terminals::Terminals::new(deliver: impl FnMut(TermMsg) -> bool + Send + 'static)`; `start(owner, doc, Checked, env, cols, rows) -> Result<(), String>`; `write(doc, bytes)`; `resize(doc, cols, rows)`; `kill(doc)`; `kill_owner(owner)`; `snapshot(doc) -> Option<TermScreen>`. `TermMsg::{Wakeup(DocumentId), Exit(DocumentId, Option<i32>)}`.

- [ ] Tests first: `terminal_needs_run_grant`,
  `echo_reaches_screen` (`sh -c 'printf hello'` → row 0 starts
  `hello`), `colors_map_to_theme` (`printf '\e[31mR'` → `Ansi(1)`),
  `resize_reaches_program` (`stty size` after a resize prints the new
  size), `exit_calls_on_exit`, `unload_kills_terminal`,
  `pty_write_answers_cursor_query` (`\e[6n` gets an answer).
- [ ] Implement; run `cargo test -p flash-app terminal`.
- [ ] Commit `A terminal for plugins: ed:terminal on alacritty_terminal and a PTY`.

### Task 8: The bundled terminal plugin, docs, the 13d-2 report

**Files:** `plugins/terminal/{plugin.toml,init.luau}`,
`apps/flash/src/bundled.rs` (defaults), `docs/reference/plugins.md`,
`docs/stages/stage-13d-2.md`, `docs/DECISIONS.md` (162).

- [ ] Tests first (`plugins_tests.rs`): `ctrl_slash_toggles_shell_dock`,
  `same_shell_comes_back`, `shell_exit_closes_dock` (Review Focus 5),
  `space_G_opens_lazygit_float` (with a stub `lazygit` script on a temp
  `PATH`), `lazygit_esc_sent_at_once`.
- [ ] Implement the plugin and docs.
- [ ] Gate as Task 5, plus a manual run (`flash`, `C-/`, `ls`, `esc
  esc`, `C-/`; `space G` with lazygit installed) recorded in the report.
- [ ] Report (new dependency and why; deferred minors) and DECISIONS
  162; commit `docs: Stage 13d-2 report and DECISIONS 162, closing Stage 13d`.
