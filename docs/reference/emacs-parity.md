# Extending Flash the way you extend Emacs

What an Emacs user reaches for when extending the editor, and what
Flash's Luau plugin API offers in its place, as of Stage 14
(2026-12-03, on main after Stages 13d and 13e). Each row names the API
(see [plugins.md](plugins.md)), and says what is missing where
something is. "Stage 14" marks what this stage added while building the
agent, agent-files, notes and mail plugins. Plugins draw the same in the
terminal and in the GPU window (`apps/flash-gui`): both render through
the same cell grid.

## Covered

| Emacs | Flash | Notes |
|---|---|---|
| `defun` + `interactive`, `M-x` | `ed:command(name, doc, fn)`; `:name`, the command palette (`space ?`) | A command takes an argument and a count. |
| `M-:` (`eval-expression`), `ielm` | `:lua <code>` | **Stage 14.** In the init script's globals (or plugin `user`'s), `ed` bound; refused to plugins. |
| `global-set-key`, mode maps | `ed:bind(mode, {keys = cmd})` | Per mode, as a layer owned by the plugin. |
| `local-set-key`, buffer-local maps | `ed:bind_local(buffer_or_pane, mode, {...})` | Pane over buffer over global. |
| Prefix keys, `which-key` | key tries; `ed:pending()`, the `pending` event; bundled which-key | |
| `add-hook` / `remove-hook` | `ed:on(kinds, {filter}, fn)` / `ed:off(hook)` | **`ed:off` is Stage 14.** Filters run in Rust (buffer, pane, mode, language, plugin event name). A hook gets only the kinds it named (fixed in Stage 14). |
| `advice-add :around` | `ed:override(name, doc, fn)` + `ed:run_beneath` | notes overrides `goto-file` this way. |
| Major and minor modes | `ed:mode` (input modes); hooks filtered by language; buffer-local keys, view state and per-view options | No single "minor mode" object: a plugin combines these. |
| `defcustom`, `setq-local` | `ed:option{...}` (typed, `:set`, config `[options]`); `ed:get`/`ed:set` per view | |
| Buffer-local variables | `ed:state(view, key, value)` | Per view and plugin, not saved. |
| Faces, themes | theme scopes; any scope name a plugin uses (`ui.notes.link`, ...) | Defaults in the default config. |
| Text properties, overlays: `face` | `ed:mark(v, ranges, scope)` | Markers that follow edits. |
| Overlays: `read-only` | `ed:mark(..., {read_only = true})` | Stage 13c. mail's draft separator uses it. |
| Fringe bitmaps, `hl-line`, `after-string` at line end | `ed:decorate(v, {{line, sign, line_scope, text}})` | Stage 13c. |
| Mode line | `ed:segment(name, fn)`, `ed:refresh_segments()` | **`refresh_segments` is Stage 14** (`force-mode-line-update`). |
| Header line | a panel's `title`/`header`/`footer` | A dock shows title and header only. |
| `message`, echo area | `ed:notify`, `ed:toast` (with progress by ID) | |
| `read-string`, `completing-read`, `y-or-n-p` | `ed:input(prompt, default)`, `ed:pick{items}`, `ed:confirm` | **The `(prompt, default)` form is Stage 14.** In tasks: they wait without blocking. |
| Special-mode buffers (dired, magit) | `ed:buffer{...}` (scratch, read-only), panels (floats, docks), local keys | explorer, git, agent, mail are built so. |
| `pop-to-buffer`, side windows | `ed:panel{kind = "float" or "dock", panes}`; `ed:open(path, {target})` | |
| Process buffers (comint) | `ed:append(buffer, text)` | **Stage 14.** O(text) for a read-only buffer. |
| `make-process` (filter, sentinel), `process-send-string` | `ed:spawn{cmd, on_stdout, on_stderr, on_exit}`, `job:write` | Callbacks have 1 ms: queue, then work in `ed:after(0, fn)`. |
| `call-process` | `ed:run{cmd, cwd, stdin}` in a task | Programs by grant; may run in the plugin's data directory (Stage 14). |
| `run-at-time`, `run-with-timer` | `ed:after(ms, fn)`, `ed:every(ms, fn)` | |
| File I/O (`insert-file-contents`, `write-region`, `directory-files`) | `ed:fs_read`, `fs_write`, `fs_list`, `fs_stat`, `fs_mkdir`, `fs_rename`, `fs_copy`, `fs_trash`, `fs_remove` | By grant. |
| `user-emacs-directory` | `ed:data_dir()` | **Stage 14.** Readable and writable by its plugin without a grant. |
| `revert-buffer` | `reload`, `reload-force`, `reload-all` (`ed:run("reload", path)`) | **Stage 14.** One undoable edit of what differs. |
| `format-time-string`, `current-time` | `time.date`, `time.now`, `time.parts` | **Stage 14.** In the system time zone. |
| `json-parse-string`, `secure-hash`, `base64-encode-string` | `json`, `hash.sha256`, `base64` | **`base64` is Stage 14.** |
| `provide` / `require` | `require("./module")` in a package; `ed:provide` / `ed:service` between plugins | Service calls run as the provider, on copies, synchronously. |
| Custom events between packages | `ed:emit(name, data)`, `ed:on("plugin", {name = ...})` | The agent's `agent:edited` / `agent:done`. |
| `xref`, `eglot` requests | `ed:symbols(v)`, `ed:lsp_request(v, method, params, {at})`, `ed:diagnostics(v)` | Stage 13c. |
| `treesit-node-at` | `ed:syntax_node(v, offset)` in a task | Stage 13c. |
| Autoloads | a package's manifest `commands`, `keys`, `events = ["pending"]` | Lazy: loaded on first use. |
| `url-retrieve`, `plz` | `ed:http{url, ...}` in a task, by `net:<host>` grant | Stage 13d, through the system `curl`. |
| `auth-source` | `ed:secret(name)` in a task, by `secret:<name>` grant | Stage 13d. `[secrets]` names an environment variable or a file. |
| `file-notify-add-watch` | `ed:watch(path, fn)` | Stage 13d. With `reload` it makes `auto-revert-mode`; agent-files still polls its log once a second. |
| `vterm`, `eshell` | `ed:terminal{cmd, ...}`; the bundled terminal plugin (`C-/`, lazygit on `space G`) | Stage 13d-2. |
| `load-theme`, `custom-set-faces` at runtime | `ed:theme(styles)`, a layer per plugin | Stage 13d. The user's `[theme]` still wins. |
| `this-command`, the caller of advice | `ed:caller()` in an override | Stage 13e. |
| `package.el` | packages on disk (`plugin.toml`); bundled plugins | Downloading is a non-goal. |

## Not covered yet

| Emacs | What Flash lacks | Where it would come from |
|---|---|---|
| Overlays: `invisible`, `display`, `before-string` (folding, conceal, inline hints) | Hidden ranges and inline virtual text | Designed in `docs/stages/stage-13c-3.md`; for the performance stage, since it changes the layout's hot path. notes dims markup instead of hiding it. |
| `completion-at-point-functions` | Plugin sources for the completion popup | A new stage: the popup takes items from the language server only. notes inserts links through a picker instead. |
| `run-with-idle-timer` | Idle timers | A debounce (`after` re-armed by a hook) serves (git signs, notes). |
| `edebug`, the debugger | Stepping through Luau | Errors carry a traceback; `:plugin-panel` shows each plugin's cost and last error. |
| Persistent variables (`savehist`, `desktop`) | Saving `ed:state` | `ed:data_dir()` with `json` does it by hand. |
| Registers and the kill ring from Lisp | Reading and setting registers | Only `ed:clipboard(text)`. |
| Services that wait (a function that runs a program) | A service call is synchronous and cannot yield | A backend that runs programs is a module in its own package (mail's notmuch.luau), or answers through events (the agent's plugin backends). |
