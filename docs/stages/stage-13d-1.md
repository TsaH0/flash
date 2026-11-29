# Stage 13d-1 — Secrets, HTTP, watching, themes

Status: **done** (2026-11-29). Built on the owner's instruction to carry
on without stopping at each gate; this report is for review afterwards.
Branch `stage-13d`. Plan: `docs/superpowers/plans/2026-11-29-stage-13d-terminal-net-watch-theme.md`
(`f11bd35`). How it was built: DECISIONS 161.

## Commits

| Part | Commit | What |
|---|---|---|
| D1 | `d99b4a1` | Secrets: `[secrets]`, `secret:<name>`, `ed:secret` |
| D2 | `9c720c3` | HTTP: `ed:http` through `curl`, `net:<host>` |
| D3 | `067694a` | File watching: `ed:watch` on inotify |
| D4 | `3f21ec1` | A theme layer per plugin: `ed:theme` |
| — | `5c08d9e` | An older grant test used `net:x` as its unknown grant |
| D5 | `6c028b4` | The Noctalia plugin, and the reference docs |

## What was built

- **Secrets.** `[secrets] name = { env = "VAR" }` or `{ file = "~/path" }`
  says where a value is; the config never holds the value (an inline
  `value` is refused, and the error does not repeat it).
  - `ed:secret(name)` in a task: through a `secret:<name>` grant, read
    when asked (the first line of a file, trimmed), or `nil` and why
    (`not configured`, unset, unreadable, empty).
  - The answer type `SecretValue` prints as `SecretValue(<n bytes>)` in
    `Debug`, so no log or assertion message shows one. `HttpJob`'s
    `Debug` shows header names only.
- **HTTP.** `ed:http{url, method?, headers?, body?, timeout_ms?,
  max_bytes?}` in a task returns `{status, headers, body, truncated}`.
  - **The grant** is checked on the URL Rust parsed (`netjob::check_url`):
    `net:<host>` exactly, or `net:*.domain` for its subdomains only;
    `https`, or `http` for this machine only; no user name or password.
  - **The program** is the system `curl`. Its arguments are fixed:
    `-q` (no `~/.curlrc`), `--proto =http,https`, `--max-redirs 0` and no
    `-L`, `--max-time`, `-K -`. The request (URL, method, headers, body)
    goes in a curl config on stdin, so nothing secret is ever an
    argument (visible in `/proc/<pid>/cmdline`).
  - **No file reads through curl:** the body is sent with `data-raw`,
    which has no `@file` form; header names are HTTP tokens, which
    cannot start with `@`.
  - **The response:** `--write-out` reports on stderr how many header
    bytes came first. So a body that starts like a status line stays the
    body, and only the last header block counts (after a `100 Continue`
    or a proxy's `CONNECT`).
  - It runs on the program threads (the 8-per-plugin and 32-in-all caps,
    killed on unload). Those now keep output as bytes (`RawOutput`), so a
    binary body survives; `ed:run`'s text is the same lossy conversion as
    before.
- **Watching.** `ed:watch(path, fn)` returns a Watch (`cancel`,
  `active`).
  - One thread owns an inotify descriptor and a wake pipe and `poll`s
    both, so it costs nothing while idle.
  - Every event of one read goes to its watch as one batch. A write's
    several kernel events (`MODIFY`, `CLOSE_WRITE`) are one `change`.
  - A file is watched through its directory, filtered to its name, so a
    rename over it (an atomic save) is seen as a `create`. Watches of
    one directory share a kernel watch, removed with the last of them.
  - Errors (no grant, a missing directory, the directory going) come to
    `fn` as one `error` event, which ends the watch.
- **Themes.** `Theme` has plugin layers between the defaults and the
  user's `[theme]`, in the order first set. `ed:theme(styles)` uses the
  config's own parser (`Style::from_parts` builds the TOML value it
  reads). Unloading clears the layer (`remove_owner`).
- **Noctalia** (`plugins/noctalia`): parses the generated `palette.lua`
  with a pattern (`key = "#rrggbb"`), maps it onto Flash's `ui.*`,
  `syntax.*` and `diagnostic.*` scopes as the Neovim colorscheme maps it
  onto groups, and applies it again 150 ms after the palette's last
  change and on `focus-gained`. A palette missing a key is mid-write and
  keeps the last good colors.

## Changes from the plan

- **Secrets in a replay.** The plan said a replay answers `nil,
  "replay"`. A replay serves plugin I/O live (as files are), and an
  answer is never written to a trace, so no value can reach one either
  way. A replay now reads secrets as a live session does.
- **The body must be UTF-8 text** *(call)*. curl's config strings
  cannot carry a NUL, and arbitrary bytes would need a temporary file.
  JSON and form bodies are text; binary uploads wait for a need.
- **`net:` grants are lowercased** and refuse a host with anything but
  letters, digits, `-` and `.` (or `[…]` for IPv6).

## Review Focus results

1. **Secret leaks:** `headers_not_in_args` checks that the arguments hold
   no header value or URL. `a_secret_value_is_redacted_in_debug_output`
   and `a_job_debug_hides_header_values` check `Debug`.
2. **Redirects:** `args_never_follow_redirects`, `parse_redirect_status`,
   and an end-to-end 302 from a local server
   (`http_returns_a_redirect_and_refuses_ungranted_hosts`).
3. **A burst of file events:** `burst_is_one_batch` drives one read of
   the kernel queue: write, rename over and remove are one batch.

## Tests

- Gate: `cargo fmt --all -- --check`, `cargo clippy --workspace
  --all-targets -- -D warnings` and `cargo test --workspace`: **1696
  passed, 0 failed**.
- New tests:
  - **core:** `config_secrets_parse`, `net_and_secret_grants_parse`,
    netjob's URL and token tests, and
    `plugin_theme_layers_rank_between_the_defaults_and_the_user`;
  - **Luau:** `theme_from_luau`;
  - **app:**
    - secrets end to end, HTTP against a one-shot local server through
      the real `curl` (a POST with headers and a body, a 302, refusals,
      argument checks);
    - the watcher's own tests: a burst is one batch, a file watch sees
      only its name and a rename over it, shared kernel watches, the
      thread;
    - watch grants, cancel, unload and the cap;
    - Noctalia: applies, keeps the last good colors, reapplies after the
      debounce.
- The HTTP tests skip themselves (with a note on stderr) where `curl` is
  missing.

## Deferred minors

- Binary request bodies (see above).
- A watch reports a directory's own deletion as `error`, and its
  attribute changes as `change`, not as separate kinds.
- `ed:http` streams nothing: the whole response arrives at once (cptui's
  OCR needs no more).
- The flaky `api_tests::hooks_get_one_table_per_event` (seen once at the
  start of this session under full-workspace load, before any 13d
  change) was not touched.
