-- Git on `space g` (Stage 13b; design "Git (13b)"), on the plugin API
-- only: the status in sections with stage and unstage per file, the
-- selected file's diff, branches (check out, create), the log with each
-- commit's files and diff, and a commit message written in a buffer.
-- Every git call is `ed:run` through the `run:git` grant, in a task.
-- Destructive actions ask first.

local ed = ...
local model = require("./model")

local function buf(name, read_only)
    return ed:buffer({ name = "git://" .. name, text = "", read_only = read_only })
end

local S = {
    list = buf("status", true),
    diff = buf("diff", true),
    message = buf("COMMIT_EDITMSG", false),
    panel = nil,
    dock = nil,
    -- "status", "branches" or "log".
    view = "status",
    rows = {},
    status = nil,
    branches = {},
    log = {},
    -- One diff task at a time; `again` asks it to run once more.
    showing = false,
    again = false,
}

local FOOTER = {
    status = "[s] Stage  [u] Unstage  [X] Discard  [c] Commit  [b] Branches  [l] Log  [q] Close",
    branches = "[ret] Check out  [n] New branch  [esc] Status  [q] Close",
    log = "[esc] Status  [R] Refresh  [q] Close",
}

local function alive(ed)
    return S.panel ~= nil and (pcall(ed.panel_pane, ed, S.panel, 1))
end

-- `git args...` in a task (in `cwd`, or the editor's): the result, or nil and git's own words.
local function git(ed, args, stdin, cwd)
    local cmd = { "git" }
    for _, a in ipairs(args) do
        cmd[#cmd + 1] = a
    end
    local r, err = ed:run({ cmd = cmd, stdin = stdin, cwd = cwd, max_output = 4 * 1024 * 1024 })
    if r == nil then
        return nil, err
    end
    if r.code ~= 0 then
        local why = r.stderr ~= "" and r.stderr or r.stdout
        return nil, (string.gsub(why, "%s+$", ""))
    end
    return r.stdout
end

-- The branch checked out, for the status line (the `git` service, Stage
-- 13e). In a task.
local function read_branch(ed)
    local out = git(ed, { "rev-parse", "--abbrev-ref", "HEAD" })
    local branch = out and (string.gsub(out, "%s+$", "")) or nil
    if branch ~= S.branch then
        S.branch = branch
        ed:emit("changed", {})
    end
end

local function line_of(ed, v)
    local r = ed:ranges(v)
    return ed:lines(v, { r[2] })[1] + 1
end

local function go(ed, v, i)
    local n = ed:line_count(v)
    i = math.max(1, math.min(i, n))
    local spans = ed:line_spans(v, { i - 1 })
    ed:set_ranges(v, { spans[1], spans[1] })
end

local function selected(ed)
    if not alive(ed) then
        return nil
    end
    return S.rows[line_of(ed, ed:panel_pane(S.panel, 1))]
end

local function header(ed)
    local branch = S.status and S.status.branch or ""
    local what = S.view == "status" and "" or ("  " .. S.view)
    ed:panel_set(S.panel, { header = branch .. what, footer = FOOTER[S.view] })
end

-- Fills the list pane with `rows` ({text, ...}), the cursor on `at`.
local function show_rows(ed, rows, at)
    S.rows = rows
    local text = {}
    for i, r in ipairs(rows) do
        text[i] = r.text
    end
    ed:set_text(S.list, table.concat(text, "\n"))
    go(ed, ed:panel_pane(S.panel, 1), at or 1)
    header(ed)
end

-- The right pane for the selected row, in a task.
local function show_diff(ed)
    local r = selected(ed)
    local text
    if r == nil then
        text = ""
    elseif S.view == "status" and r.file then
        local f = r.file
        if f.section == "untracked" then
            text = "(untracked: " .. f.path .. ")"
        else
            local args = { "diff", "--no-color" }
            if f.section == "staged" then
                args[#args + 1] = "--cached"
            end
            args[#args + 1] = "--"
            args[#args + 1] = ":/" .. f.path
            local out, err = git(ed, args)
            text = out or ("(" .. err .. ")")
        end
    elseif S.view == "branches" and r.branch then
        local out, err = git(ed, { "log", "--no-color", "--format=%h %s", "-n", "30", r.branch.name, "--" })
        text = out or ("(" .. err .. ")")
    elseif S.view == "log" and r.commit then
        local out, err = git(ed, { "show", "--no-color", "--stat", "--patch", r.commit.hash, "--" })
        text = out or ("(" .. err .. ")")
    else
        text = ""
    end
    if alive(ed) then
        ed:set_text(S.diff, text)
        go(ed, ed:panel_pane(S.panel, 2), 1)
    end
end

local function refresh_diff(ed)
    if S.showing then
        S.again = true
        return
    end
    S.showing = true
    ed:task(function(ed)
        repeat
            S.again = false
            local ok, err = pcall(show_diff, ed)
            if not ok and alive(ed) then
                ed:set_text(S.diff, "(" .. tostring(err) .. ")")
            end
        until not S.again or not alive(ed)
        S.showing = false
    end)
end

-- Reads the current view from git into the list pane. In a task.
local function load(ed, at)
    if S.view == "status" then
        local out, err = git(ed, { "status", "--porcelain=v1", "-b", "-z" })
        if not alive(ed) then
            return
        end
        if out == nil then
            S.status = { branch = "", staged = {}, unstaged = {}, untracked = {} }
            show_rows(ed, { { text = "  (" .. err .. ")" } }, 1)
            ed:notify("git: " .. err)
            return
        end
        S.status = model.status(out)
        show_rows(ed, model.status_rows(S.status), at)
    elseif S.view == "branches" then
        local out, err = git(ed, { "branch", "--format=%(HEAD)%(refname:short)" })
        if not alive(ed) then
            return
        end
        local rows = {}
        for _, b in ipairs(out and model.branches(out) or {}) do
            rows[#rows + 1] = { text = (b.current and "* " or "  ") .. b.name, branch = b }
        end
        if #rows == 0 then
            rows[1] = { text = "  (" .. (err or "no branches yet") .. ")" }
        end
        show_rows(ed, rows, at)
    else
        local out, err = git(ed, { "log", "--no-color", "--format=%h%x09%s", "-n", "200" })
        if not alive(ed) then
            return
        end
        local rows = {}
        for _, c in ipairs(out and model.log(out) or {}) do
            rows[#rows + 1] = { text = c.hash .. "  " .. c.subject, commit = c }
        end
        if #rows == 0 then
            rows[1] = { text = "  (" .. (err or "no commits yet") .. ")" }
        end
        show_rows(ed, rows, at)
    end
    refresh_diff(ed)
end

local function reload(ed, keep)
    local at = 1
    if keep and alive(ed) then
        at = line_of(ed, ed:panel_pane(S.panel, 1))
    end
    ed:task(function(ed)
        load(ed, at)
    end)
end

local function open_panel(ed)
    S.panel = ed:panel({
        kind = "float",
        title = "Git",
        footer = FOOTER[S.view],
        collapse_below = 85,
        panes = {
            { buffer = S.list, width = "40%", primary = true },
            { buffer = S.diff },
        },
        focus = 1,
    })
    ed:set("cursor-line", true, ed:panel_pane(S.panel, 1))
end

local function close(ed)
    if S.panel ~= nil then
        pcall(ed.panel_close, ed, S.panel)
    end
    S.panel = nil
end

-- ---- Signs (Stage 13c): added, changed and removed lines of a file ----
--
-- The buffer's text against the file in the index, so the signs follow
-- unsaved edits. The index's copy is read once per file (`git show`) and
-- read again after a git action or on focus; the diff itself is Luau.
-- A file outside a repository or not in the index has none.

-- Lines added or removed past which a buffer falls back to `git diff`
-- of the file as saved (the Luau diff's cost grows with them).
local LIMIT = 400
-- Lines and bytes of buffer past which the same: 400 edits in 20,000
-- lines take about 22 ms of the 50 ms budget (release build).
local MAX_LINES = 20000
local MAX_BYTES = 1024 * 1024

-- path -> the index's text, or false (none); view -> the revision drawn.
S.base = {}
S.drawn = {}
S.timer = nil
-- view -> {rev, list, none?}: the hunks the signs were drawn from (Stage
-- 13e); view -> the sign items; view -> {line, text}: line blame shown.
S.hunks = {}
S.items = {}
S.blame = {}

-- View `v`'s git decorations: its signs and its line blame. The git
-- plugin marks nothing else in files, so all its marks there are these.
local function redecorate(ed, v)
    ed:unmark(v)
    local items = {}
    for _, it in ipairs(S.items[v] or {}) do
        items[#items + 1] = it
    end
    local b = S.blame[v]
    if b ~= nil and b.line < ed:line_count(v) then
        items[#items + 1] = { line = b.line, text = b.text, text_scope = "ui.virtual-text" }
    end
    if #items > 0 then
        ed:decorate(v, items)
    end
end

local function split(p)
    -- A file opened by a relative path (`dragon a.rs`) is under the start
    -- directory (Stage 13e: it had no signs and no blame).
    if string.sub(p, 1, 1) ~= "/" then
        p = path.join(path.start(), p)
    end
    local dir, name = string.match(p, "^(.*)[/\\]([^/\\]+)$")
    if dir == "" then
        dir = "/"
    end
    return dir, name
end

-- The index's text of `path`, or false. In a task.
local function base_of(ed, path)
    local b = S.base[path]
    if b == nil then
        local dir, name = split(path)
        local out = name and git(ed, { "show", ":./" .. name }, nil, dir)
        b = out or false
        S.base[path] = b
    end
    return b
end

-- The hunks of view `v`'s buffer against the index: the Luau diff, or
-- `git diff` of the file on disk past LIMIT (then `true` second: their
-- lines are the saved file's, not the buffer's). Nil for none. In a task.
local function hunks_of(ed, v, path)
    local base = base_of(ed, path)
    if base == false then
        return nil
    end
    local len = ed:len(v)
    if len <= MAX_BYTES and #base <= MAX_BYTES and ed:line_count(v) <= MAX_LINES then
        local hunks = model.diff(string.split(base, "\n"), string.split(ed:text(v, 0, len), "\n"), LIMIT)
        if hunks then
            return hunks, false
        end
    end
    local dir, name = split(path)
    local out = git(ed, { "diff", "-U0", "--no-color", "--", name }, nil, dir)
    return out and model.hunks(out), true
end

-- The signs of view `v`'s file, again unless its revision is the one
-- drawn (or `force`). In a task.
local function signs_for(ed, v, force)
    local ok, path = pcall(ed.path, ed, v)
    if not ok or path == nil then
        return
    end
    local rev = ed:revision(v)
    if not force and S.drawn[v] == rev then
        return
    end
    local hunks, from_disk = hunks_of(ed, v, path)
    -- The view may have closed, or its text changed, while git ran.
    local live, now = pcall(ed.revision, ed, v)
    if not live then
        S.drawn[v] = nil
        return
    end
    if now ~= rev then
        return
    end
    S.drawn[v] = rev
    S.hunks[v] = { rev = rev, list = hunks or {}, none = hunks == nil, disk = from_disk == true }
    local n = ed:line_count(v)
    local items = {}
    for _, s in ipairs(hunks and model.signs(hunks) or {}) do
        if s.line < n then
            items[#items + 1] = { line = s.line, sign = s.sign, sign_scope = s.scope }
        end
    end
    S.items[v] = items
    redecorate(ed, v)
    -- For the status line: the counts may have moved (Stage 13e).
    ed:emit("changed", {})
end

-- `signs_for(v, force)` in a task of its own, unless one is waiting to
-- start (it then takes `force` too): a view has at most one waiting.
S.queued = {}
local function queue(ed, v, force)
    local q = S.queued[v]
    if q ~= nil then
        S.queued[v] = q or force or false
        return
    end
    S.queued[v] = force or false
    ed:task(function(ed)
        local f = S.queued[v]
        S.queued[v] = nil
        signs_for(ed, v, f)
    end)
end

-- Every open view of `buffer` (or every view), its signs again; `fresh`
-- reads the index again first.
local function refresh_signs(ed, buffer, fresh)
    if fresh then
        S.base = {}
    end
    for _, v in ipairs(ed:views()) do
        if buffer == nil or ed:buffer_of(v) == buffer then
            queue(ed, v, fresh)
        end
    end
end

-- Runs `git args` and refreshes; says git's words if it failed.
local function act(ed, args, done)
    ed:task(function(ed)
        local out, err = git(ed, args)
        if out == nil then
            ed:notify("git: " .. err)
        elseif done then
            ed:notify("git: " .. done)
        end
        refresh_signs(ed, nil, true)
        read_branch(ed)
        if alive(ed) then
            load(ed, line_of(ed, ed:panel_pane(S.panel, 1)))
        end
    end)
end

-- The files a row stands for: its own, or its section's (on a header).
local function files_of(r, section)
    if r == nil or S.view ~= "status" then
        return {}
    end
    if r.file then
        return (section == nil or r.file.section == section) and { r.file } or {}
    end
    local list = {}
    local key = string.lower(string.match(r.text, "^(%a+)") or "")
    for _, f in ipairs((S.status and S.status[key]) or {}) do
        if section == nil or f.section == section then
            list[#list + 1] = f
        end
    end
    return list
end

local function paths(files)
    local args = {}
    for _, f in ipairs(files) do
        args[#args + 1] = ":/" .. f.path
    end
    return args
end

local actions = {}

function actions.stage(ed)
    local files = {}
    for _, f in ipairs(files_of(selected(ed))) do
        if f.section ~= "staged" then
            files[#files + 1] = f
        end
    end
    if #files == 0 then
        return
    end
    local args = { "add", "--" }
    for _, p in ipairs(paths(files)) do
        args[#args + 1] = p
    end
    act(ed, args, nil)
end

function actions.unstage(ed)
    local files = files_of(selected(ed), "staged")
    if #files == 0 then
        return
    end
    local args = { "restore", "--staged", "--" }
    for _, p in ipairs(paths(files)) do
        args[#args + 1] = p
    end
    act(ed, args, nil)
end

function actions.discard(ed)
    local r = selected(ed)
    local files = files_of(r, "unstaged")
    if #files == 0 then
        if r and r.file and r.file.section == "untracked" then
            ed:notify("git: " .. r.file.path .. " is untracked; remove it in the explorer")
        end
        return
    end
    local what = #files == 1 and files[1].path or (#files .. " files")
    ed:task(function(ed)
        if not ed:confirm("Discard the changes to " .. what .. "? They cannot be undone.") then
            return
        end
        local args = { "restore", "--" }
        for _, p in ipairs(paths(files)) do
            args[#args + 1] = p
        end
        local out, err = git(ed, args)
        ed:notify(out and ("git: discarded " .. what) or ("git: " .. err))
        refresh_signs(ed, nil, true)
        if alive(ed) then
            load(ed, line_of(ed, ed:panel_pane(S.panel, 1)))
        end
    end)
end

function actions.commit(ed)
    if S.status == nil or #S.status.staged == 0 then
        ed:notify("git: nothing staged (s stages a file)")
        return
    end
    local staged = {}
    for _, f in ipairs(S.status.staged) do
        staged[#staged + 1] = "#   " .. f.code .. " " .. f.path
    end
    ed:set_text(
        S.message,
        "\n# The commit message for " .. S.status.branch .. ". C-c C-c commits, C-c C-k abandons.\n"
            .. "# Lines starting with # are left out. Staged:\n"
            .. table.concat(staged, "\n")
    )
    close(ed)
    S.dock = ed:panel({
        kind = "dock",
        side = "bottom",
        size = "40%",
        title = "Commit",
        header = S.status.branch,
        panes = { { buffer = S.message, primary = true } },
        focus = 1,
    })
end

local function close_dock(ed)
    if S.dock ~= nil then
        pcall(ed.panel_close, ed, S.dock)
    end
    S.dock = nil
end

function actions.commit_now(ed)
    if S.dock == nil then
        return
    end
    local v = ed:panel_pane(S.dock, 1)
    local message = model.message(ed:text(v, 0, ed:len(v)))
    if message == "" then
        ed:notify("git: an empty message; nothing committed (C-c C-k abandons)")
        return
    end
    close_dock(ed)
    ed:task(function(ed)
        local out, err = git(ed, { "commit", "-F", "-" }, message)
        ed:notify(out and ("git: " .. (string.match(out, "^[^\n]*") or "committed")) or ("git: " .. err))
        open_panel(ed)
        S.view = "status"
        load(ed, 1)
    end)
end

function actions.abandon(ed)
    close_dock(ed)
    ed:notify("git: commit abandoned")
    open_panel(ed)
    reload(ed, false)
end

function actions.branches(ed)
    S.view = "branches"
    reload(ed, false)
end

function actions.log(ed)
    S.view = "log"
    reload(ed, false)
end

function actions.back(ed)
    if S.view == "status" then
        close(ed)
    else
        S.view = "status"
        reload(ed, false)
    end
end

function actions.new_branch(ed)
    if S.view ~= "branches" then
        return
    end
    ed:task(function(ed)
        local name = ed:input({ prompt = "New branch: " })
        if name == nil or name == "" then
            return
        end
        local out, err = git(ed, { "switch", "-c", name })
        ed:notify(out and ("git: on a new branch " .. name) or ("git: " .. err))
        if alive(ed) then
            S.view = "status"
            load(ed, 1)
        end
    end)
end

function actions.enter(ed)
    local r = selected(ed)
    if r == nil then
        return
    end
    if S.view == "branches" and r.branch then
        if r.branch.current then
            return
        end
        local name = r.branch.name
        ed:task(function(ed)
            local dirty = S.status and (#S.status.staged + #S.status.unstaged) > 0
            if dirty and not ed:confirm("You have changes. Check out " .. name .. " anyway?") then
                return
            end
            local out, err = git(ed, { "switch", name })
            ed:notify(out and ("git: on " .. name) or ("git: " .. err))
            if alive(ed) then
                S.view = "status"
                load(ed, 1)
            end
        end)
    elseif S.view == "status" and r.file and r.file.code ~= "D" then
        local p = r.file.path
        ed:task(function(ed)
            local root = git(ed, { "rev-parse", "--show-toplevel" })
            if root == nil then
                return
            end
            close(ed)
            local ok, err = ed:open(path.join((string.gsub(root, "%s+$", "")), p), { target = "here" })
            if not ok then
                ed:notify("git: " .. err)
            end
        end)
    end
end

function actions.refresh(ed)
    reload(ed, true)
end

function actions.close(ed)
    close(ed)
end

ed:command("git", "Toggle the git panel: status, diffs, branches, log, commit", function(ed)
    if alive(ed) then
        close(ed)
        return
    end
    S.view = "status"
    open_panel(ed)
    ed:set_text(S.list, "")
    ed:set_text(S.diff, "")
    header(ed)
    ed:task(function(ed)
        load(ed, 1)
    end)
end)

ed:command("git-do", "A git panel key's action (bound in the panel only)", function(ed, arg)
    local a = actions[arg or ""]
    if a == nil then
        ed:notify("git: no action " .. tostring(arg))
        return
    end
    a(ed)
end)

ed:bind_local(S.list, "normal", {
    s = "git-do stage",
    u = "git-do unstage",
    X = "git-do discard",
    c = "git-do commit",
    b = "git-do branches",
    l = "git-do log",
    n = "git-do new_branch",
    ret = "git-do enter",
    R = "git-do refresh",
    esc = "git-do back",
    q = "git-do close",
})
for _, mode in ipairs({ "normal", "insert" }) do
    ed:bind_local(S.message, mode, {
        ["C-c C-c"] = "git-do commit_now",
        ["C-c C-k"] = "git-do abandon",
    })
end

-- ---- Hunks, blame and browse (Stage 13e D4) ----

local function live(ed, v)
    return v ~= nil and (pcall(ed.revision, ed, v))
end

-- The line of the primary cursor (a forward range's head is past it).
local function cursor_line(ed, v)
    local r = ed:ranges(v)
    local p = (ed:primary(v) - 1) * 2 + 1
    local a, h = r[p], r[p + 1]
    local line = ed:lines(v, { h })[1]
    if h > a and line > 0 then
        local sp = ed:line_spans(v, { line })
        if h == sp[1] then
            return line - 1
        end
    end
    return line
end

-- View `v`'s hunks for its text now, worked out again if it changed; nil
-- outside a repository. In a task.
local function hunks_now(ed, v)
    local h = S.hunks[v]
    if h == nil or h.rev ~= ed:revision(v) then
        signs_for(ed, v, true)
        h = S.hunks[v]
    end
    if h == nil or h.none or h.rev ~= ed:revision(v) then
        return nil
    end
    return h.list, h.rev, h.disk
end

-- The focused file view and its path, or nil.
local function file_view(ed)
    local v = ed:focus()
    local file = v and ed:path(v)
    if file == nil then
        return nil
    end
    return v, file
end

local function hunk_jump(ed, dir)
    local v = file_view(ed)
    if v == nil then
        return
    end
    ed:task(function(ed)
        local list = hunks_now(ed, v)
        local line = list and model.next_hunk(list, cursor_line(ed, v), dir)
        if line == nil then
            ed:notify("git: no hunks")
            return
        end
        local start = ed:line_spans(v, { line })[1]
        ed:set_ranges(v, { start, start })
    end)
end

ed:command("git-hunk-next", "Go to the next changed hunk of the file (against the index)", function(ed)
    hunk_jump(ed, 1)
end)
ed:command("git-hunk-prev", "Go to the previous changed hunk of the file", function(ed)
    hunk_jump(ed, -1)
end)

-- The hunk under view `v`'s cursor and the revision it is of, or nil
-- (said). In a task. Hunks of the saved file (past the signs' limits)
-- are refused while the buffer has unsaved changes: their lines would
-- be the wrong ones of the buffer (review of 13e).
local function hunk_here(ed, v)
    local list, rev, disk = hunks_now(ed, v)
    if list ~= nil and disk and ed:modified(v) then
        ed:notify("git: this file's hunks are the saved file's (it is past the signs' limits): save it first")
        return nil
    end
    local h = list and model.hunk_at(list, cursor_line(ed, v))
    if h == nil then
        ed:notify(list and "git: no hunk here" or "git: not in the index")
    end
    return h, rev
end

-- `file`'s directory, its path from the repository's top, and the top.
-- In a task.
local function where(ed, file)
    local dir, name = split(file)
    local prefix = git(ed, { "rev-parse", "--show-prefix" }, nil, dir)
    local top = git(ed, { "rev-parse", "--show-toplevel" }, nil, dir)
    if prefix == nil or top == nil then
        return nil
    end
    return dir, (string.gsub(prefix, "%s+$", "")) .. name, (string.gsub(top, "%s+$", ""))
end

ed:command("git-hunk-stage", "Stage the hunk under the cursor (its lines as the buffer has them)", function(ed)
    local v, file = file_view(ed)
    if v == nil then
        return
    end
    ed:task(function(ed)
        local h = hunk_here(ed, v)
        if h == nil then
            return
        end
        -- The buffer's lines at the revision the hunk is of, read before
        -- git runs again (an edit meanwhile does not shift them).
        local new = string.split(ed:text(v, 0, ed:len(v)), "\n")
        local dir, rel, top = where(ed, file)
        if dir == nil then
            ed:notify("git: not in a repository")
            return
        end
        local old = string.split(base_of(ed, file) or "", "\n")
        local _, err = git(ed, { "-C", top, "apply", "--cached", "--unidiff-zero", "-" }, model.patch(rel, old, new, h), dir)
        if err ~= nil then
            ed:notify("git: " .. err)
            return
        end
        ed:notify("git: staged the hunk")
        refresh_signs(ed, nil, true)
    end)
end)

ed:command("git-hunk-reset", "Put the index's lines back in place of the hunk under the cursor", function(ed)
    local v, file = file_view(ed)
    if v == nil then
        return
    end
    ed:task(function(ed)
        local h, rev = hunk_here(ed, v)
        if h == nil then
            return
        end
        local old = string.split(base_of(ed, file) or "", "\n")
        -- The hunk's lines put back, as one minimal edit: a final newline
        -- (or none) comes back as the index has it. Only a window around
        -- the hunk is read (review of 13e: the whole text of a file over
        -- 1 MiB could not be).
        local n = ed:line_count(v)
        local first, stop = model.reset_window(h, n)
        local function start_of(line)
            if line >= n then
                return ed:len(v)
            end
            return ed:line_spans(v, { line })[1]
        end
        local from = start_of(first)
        local to = stop and start_of(stop) or ed:len(v)
        local e = model.reset_edit(old, ed:text(v, from, to), first, h)
        if e ~= nil and ed:propose(v, rev, { from + e[1], from + e[2], e[3] }) == nil then
            ed:notify("git: the buffer changed; try again")
        end
    end)
end)

S.preview = { buf = buf("hunk", true), panel = nil }

local function close_preview(ed)
    if S.preview.panel ~= nil and (pcall(ed.panel_pane, ed, S.preview.panel, 1)) then
        ed:panel_close(S.preview.panel)
    end
    S.preview.panel = nil
end
actions.close_preview = close_preview

ed:command("git-hunk-preview", "Show the hunk under the cursor: its removed and added lines", function(ed)
    local v, file = file_view(ed)
    if v == nil then
        return
    end
    ed:task(function(ed)
        local h = hunk_here(ed, v)
        if h == nil then
            return
        end
        local old = string.split(base_of(ed, file) or "", "\n")
        local new = string.split(ed:text(v, 0, ed:len(v)), "\n")
        local lines = string.split(model.patch("x", old, new, h), "\n")
        -- Without the file headers; the last split is the empty tail.
        local shown = table.concat(lines, "\n", 4, #lines - 1)
        ed:set_text(S.preview.buf, shown)
        close_preview(ed)
        S.preview.panel = ed:panel({
            kind = "dock",
            side = "bottom",
            size = math.min(#lines - 4, 20) + 2,
            title = "hunk",
            panes = { { buffer = S.preview.buf } },
            focus = 1,
        })
    end)
end)

-- Line `line` (0-based) of view `v`'s buffer, blamed against its text now:
-- "<author>, <date>: <summary>", or nil and why. In a task.
local function blame_text(ed, v, line)
    local dir, name = split(ed:path(v))
    local args = { "blame", "-L", (line + 1) .. "," .. (line + 1), "--porcelain" }
    local stdin = nil
    local len = ed:len(v)
    if len <= MAX_BYTES then
        args[#args + 1] = "--contents"
        args[#args + 1] = "-"
        stdin = ed:text(v, 0, len)
    end
    args[#args + 1] = "--"
    args[#args + 1] = name
    local out, err = git(ed, args, stdin, dir)
    if out == nil then
        return nil, err
    end
    local b = model.blame(out)
    if b == nil then
        return nil, "no blame for that line"
    end
    if not b.committed then
        return "not committed yet"
    end
    return b.author .. ", " .. model.date(b.time) .. ": " .. b.summary
end

ed:command("git-blame-line", "Who last changed the cursor's line, when and why (a toast)", function(ed)
    local v = file_view(ed)
    if v == nil then
        return
    end
    local line = cursor_line(ed, v)
    ed:task(function(ed)
        local text, err = blame_text(ed, v, line)
        if text == nil then
            ed:notify("git: " .. err)
            return
        end
        ed:toast(text, { ms = 6000 })
    end)
end)

ed:command("git-browse", "The web page of the file at HEAD and the cursor's line (opened with a run:xdg-open grant)", function(ed)
    local v, file = file_view(ed)
    if v == nil then
        return
    end
    local line = cursor_line(ed, v)
    ed:task(function(ed)
        local dir, rel = where(ed, file)
        if dir == nil then
            ed:notify("git: not in a repository")
            return
        end
        local remote, err = git(ed, { "remote", "get-url", "origin" }, nil, dir)
        if remote == nil then
            ed:notify("git: " .. err)
            return
        end
        local sha = git(ed, { "rev-parse", "HEAD" }, nil, dir) or ""
        local url = model.web_url(remote, (string.gsub(sha, "%s+$", "")), rel, line + 1)
        if url == nil then
            ed:notify("git: no web page known for " .. (string.gsub(remote, "%s+$", "")))
        elseif ed:granted("run:xdg-open") then
            local r, why = ed:run({ cmd = { "xdg-open", url } })
            ed:notify(r and ("git: opened " .. url) or ("git: " .. why))
        else
            ed:notify(url .. "  (allow run:xdg-open to open it)")
        end
    end)
end)

-- Line blame (`space u b`): the cursor line's blame at its end, 500 ms
-- after the cursor rests. Its selection hook is made on first use, and
-- does nothing while off.
S.line_blame = false
S.blame_timer = nil
local blame_hooked = false

local function blame_cursor(ed)
    local v = file_view(ed)
    if v == nil then
        return
    end
    local line = cursor_line(ed, v)
    ed:task(function(ed)
        local text = blame_text(ed, v, line)
        if text == nil or not S.line_blame or not live(ed, v) then
            return
        end
        if ed:focus() ~= v or cursor_line(ed, v) ~= line then
            return
        end
        S.blame[v] = { line = line, text = "    " .. text }
        redecorate(ed, v)
    end)
end

local function clear_blame(ed, keep)
    for v, b in pairs(S.blame) do
        local ok, l = pcall(cursor_line, ed, v)
        if not ok or not keep or l ~= b.line then
            S.blame[v] = nil
            if ok then
                redecorate(ed, v)
            end
        end
    end
end

ed:command("git-blame-toggle", "Show who last changed the cursor's line, at its end, as it rests", function(ed)
    S.line_blame = not S.line_blame
    if not blame_hooked then
        blame_hooked = true
        ed:on("selection", function(ed)
            if not S.line_blame then
                return
            end
            clear_blame(ed, true)
            if S.blame_timer then
                S.blame_timer:cancel()
            end
            S.blame_timer = ed:after(500, function(ed)
                S.blame_timer = nil
                blame_cursor(ed)
            end)
        end)
    end
    if S.line_blame then
        blame_cursor(ed)
    else
        clear_blame(ed, false)
    end
    ed:notify("git: line blame " .. (S.line_blame and "on" or "off"))
end)

-- What the status line shows of the file in view `v` (a service: it
-- reads what the signs keep, and runs no git).
ed:provide("git", {
    counts = function(ed, v)
        local h = S.hunks[v]
        local added, changed, removed = 0, 0, 0
        if h ~= nil and not h.none then
            added, changed, removed = model.counts(h.list)
        end
        return { branch = S.branch, added = added, changed = changed, removed = removed }
    end,
})
ed:task(read_branch)

-- Loading is all it does: what the status line runs so that the signs
-- and the branch are there from the start (Stage 13e).
ed:command("git-start", "Start git's signs and branch (the status line runs it at startup)", function(ed)
    refresh_signs(ed, nil)
end)

ed:bind_local(S.preview.buf, "normal", { q = "git-do close_preview", esc = "git-do close_preview" })

-- Signs for files as they open, 300 ms after the last edit, and again
-- from the index on focus (git may have run elsewhere). The hook on edits
-- only moves a timer.
local PAUSE_MS = 300
ed:on("view, save, focus, document", function(ed, events)
    for _, e in ipairs(events) do
        if e.kind == "view-opened" then
            queue(ed, e.view, false)
        elseif e.kind == "view-closed" then
            S.drawn[e.view] = nil
            S.hunks[e.view], S.items[e.view], S.blame[e.view] = nil, nil, nil
        elseif e.kind == "saved" then
            refresh_signs(ed, e.buffer)
        elseif e.kind == "focus-gained" then
            refresh_signs(ed, nil, true)
            ed:task(read_branch)
        elseif e.kind == "document" then
            if S.timer then
                S.timer:cancel()
            end
            S.timer = ed:after(PAUSE_MS, function(ed)
                S.timer = nil
                refresh_signs(ed, nil)
            end)
        end
    end
end)
refresh_signs(ed, nil)

-- The right pane follows the cursor.
ed:on("selection", { buffer = S.list }, function(ed)
    if alive(ed) then
        refresh_diff(ed)
    end
end)
