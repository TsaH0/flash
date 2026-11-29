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

-- `git args...` in a task: the result, or nil and git's own words.
local function git(ed, args, stdin)
    local cmd = { "git" }
    for _, a in ipairs(args) do
        cmd[#cmd + 1] = a
    end
    local r, err = ed:run({ cmd = cmd, stdin = stdin, max_output = 4 * 1024 * 1024 })
    if r == nil then
        return nil, err
    end
    if r.code ~= 0 then
        local why = r.stderr ~= "" and r.stderr or r.stdout
        return nil, (string.gsub(why, "%s+$", ""))
    end
    return r.stdout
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

-- The signs of view `v`'s file, from `git diff -U0` against the index
-- (the file as saved). Silent for a file outside a repository. In a task.
local function signs_for(ed, v)
    local file = ed:path(v)
    if file == nil then
        return
    end
    local out = git(ed, { "diff", "-U0", "--no-color", "--", file })
    if out == nil then
        return
    end
    -- The view may have closed while git ran.
    local ok = pcall(ed.unmark, ed, v)
    if not ok then
        return
    end
    local signs = model.hunks(out)
    local n = ed:line_count(v)
    local items = {}
    for _, s in ipairs(signs) do
        if s.line < n then
            items[#items + 1] = { line = s.line, sign = s.sign, sign_scope = s.scope }
        end
    end
    if #items > 0 then
        pcall(ed.decorate, ed, v, items)
    end
end

-- Every open view of `buffer` (or every view), its signs again.
local function refresh_signs(ed, buffer)
    for _, v in ipairs(ed:views()) do
        if buffer == nil or ed:buffer_of(v) == buffer then
            ed:task(function(ed)
                signs_for(ed, v)
            end)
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
        if alive(ed) then
            load(ed, line_of(ed, ed:panel_pane(S.panel, 1)))
        end
    end)
    refresh_signs(ed, nil)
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
        refresh_signs(ed, nil)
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

-- Signs for files as they open and are saved, and for those open now.
ed:on("view, save", function(ed, events)
    for _, e in ipairs(events) do
        if e.kind == "view-opened" then
            local v = e.view
            ed:task(function(ed)
                signs_for(ed, v)
            end)
        elseif e.kind == "saved" then
            refresh_signs(ed, e.buffer)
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
