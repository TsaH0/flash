-- agent-files (Stage 14): which files an agent edited, what it changed,
-- and a way back. `space A` opens a float: the files (edits, lines added
-- and removed) beside the selected file's diff against its content before
-- the agent touched it. `ret` opens it, `r` reverts it (asks first), `x`
-- forgets it. In an edited file's buffer, the changed lines carry a sign.
--
-- Where edits come from:
-- - the agent plugin's `agent:edited` events (any of its backends);
-- - a log any agent can append to, one JSON object per line
--   (`{"path": "...", "tool": "..."}`): `edits.jsonl` in this plugin's
--   own directory (`ed:data_dir()`), polled each second. A Claude Code
--   PostToolUse hook can write it (see the reference).
--
-- The content before: the open buffer's text when the first edit is
-- reported (an open buffer keeps it until the agent's turn ends), else
-- the file in git's index (with `run:git`), else unknown (no diff, no
-- revert). Grants it may use: fs.read:. (diffs), fs.write:. (revert),
-- open:. (open), run:git (baselines); none by default.

local ed = ...
local diff = require("./diff")

ed:option({
    name = "agent-files-log",
    doc = "Poll agent-files' edits.jsonl (in its data directory) for edits made by agents outside Dragon.",
    kind = "bool",
    default = true,
})

local FOOTER = "[ret] Open  [r] Revert  [x] Forget  [c] Clear  [R] Refresh  [q] Close"
local CONTEXT = 3
local LIMIT = 2000

local S = {
    list = ed:buffer({ name = "agent-files://files", text = "", read_only = true }),
    diff = ed:buffer({ name = "agent-files://diff", text = "", read_only = true }),
    panel = nil,
    -- path -> {path, edits, tools = {name = true}, first, last, base
    -- (string, or nil unknown), how ("buffer" | "git")}
    files = {},
    rows = {},
    log_at = 0,
    showing = false,
}

local function alive(ed)
    return S.panel ~= nil and (pcall(ed.panel_pane, ed, S.panel, 1))
end

local function log_path(ed)
    return path.join(ed:data_dir(), "edits.jsonl")
end

-- The view showing `p`, if one does.
local function view_of(ed, p)
    for _, v in ipairs(ed:views()) do
        local ok, vp = pcall(ed.path, ed, v)
        if ok and vp == p then
            return v
        end
    end
    return nil
end

local function git(ed, args, cwd)
    local cmd = { "git" }
    for _, a in ipairs(args) do
        cmd[#cmd + 1] = a
    end
    local ok, r = pcall(ed.run, ed, { cmd = cmd, cwd = cwd, max_output = 4 * 1024 * 1024 })
    if not ok or r == nil or r.code ~= 0 then
        return nil
    end
    return r.stdout
end

-- The current text of `p`: its buffer's, else the file's. In a task.
local function current(ed, p)
    local v = view_of(ed, p)
    if v then
        local n = ed:len(v)
        if n <= 1024 * 1024 then
            return ed:text(v, 0, n)
        end
        return nil, "over 1 MiB"
    end
    local text, why = ed:fs_read(p)
    return text, why
end

-- The entry's hunks (and the texts' lines) against its base. In a task.
local function compare(ed, f)
    if f.base == nil then
        return nil, "the content before the agent is unknown"
    end
    local now, why = current(ed, f.path)
    if now == nil then
        return nil, why or "cannot read it"
    end
    local a, b = diff.lines(f.base), diff.lines(now)
    local hunks = diff.hunks(a, b, LIMIT)
    if hunks == nil then
        return nil, "too many changes to show"
    end
    return { hunks = hunks, a = a, b = b, now = now }
end

-- ---- Signs in the edited files' buffers ----

local SIGN = { added = "▎", changed = "▎", removed = "▁" }

local function sign_view(ed, v, f)
    local c = compare(ed, f)
    if not pcall(ed.unmark, ed, v) or c == nil then
        return
    end
    local items = {}
    local n = ed:line_count(v)
    for _, m in ipairs(diff.marks(c.hunks)) do
        if m.line < n then
            items[#items + 1] = { line = m.line, sign = SIGN[m.kind], sign_scope = "ui.sign.agent" }
        end
    end
    if #items > 0 then
        pcall(ed.decorate, ed, v, items)
    end
end

local function refresh_signs(ed)
    ed:task(function(ed)
        for _, v in ipairs(ed:views()) do
            local ok, p = pcall(ed.path, ed, v)
            local f = ok and p and S.files[p]
            if f then
                sign_view(ed, v, f)
            end
        end
    end)
end

-- ---- The panel ----

local function rows()
    local list = {}
    for _, f in pairs(S.files) do
        list[#list + 1] = f
    end
    table.sort(list, function(x, y)
        if x.last ~= y.last then
            return x.last > y.last
        end
        return x.path < y.path
    end)
    return list
end

local function relative(p)
    local start = path.start()
    if string.sub(p, 1, #start + 1) == start .. "/" then
        return string.sub(p, #start + 2)
    end
    return p
end

local function selected(ed)
    if not alive(ed) then
        return nil
    end
    local v = ed:panel_pane(S.panel, 1)
    local line = ed:lines(v, { ed:ranges(v)[2] })[1] + 1
    return S.rows[line]
end

local function show_diff(ed)
    local f = selected(ed)
    local text
    if f == nil then
        text = "(no files edited by an agent yet)"
    else
        local c, why = compare(ed, f)
        local head = relative(f.path) .. "\n" .. f.edits .. (f.edits == 1 and " edit" or " edits")
            .. (f.how and (", before: " .. (f.how == "git" and "git's index" or "its buffer")) or "")
            .. "\n\n"
        if c == nil then
            text = head .. "(" .. why .. ")"
        elseif #c.hunks == 0 then
            text = head .. "(no change left)"
        else
            text = head .. table.concat(diff.unified(c.a, c.b, c.hunks, CONTEXT), "\n")
        end
    end
    if alive(ed) then
        ed:set_text(S.diff, text)
        local v = ed:panel_pane(S.panel, 2)
        ed:unmark(v)
        -- `+` lines and `-` lines in the signs' colors.
        local added, removed = {}, {}
        local at = 0
        for line in string.gmatch(text .. "\n", "([^\n]*)\n") do
            local c = string.sub(line, 1, 1)
            if c == "+" then
                added[#added + 1] = at
                added[#added + 1] = at + #line
            elseif c == "-" then
                removed[#removed + 1] = at
                removed[#removed + 1] = at + #line
            end
            at += #line + 1
        end
        if #added > 0 then
            ed:mark(v, added, "ui.sign.added")
        end
        if #removed > 0 then
            ed:mark(v, removed, "ui.sign.removed")
        end
    end
end

-- Draws the list (and the selected file's diff), in a task.
local function draw(ed, keep)
    if not alive(ed) then
        return
    end
    local at = 1
    if keep then
        local v = ed:panel_pane(S.panel, 1)
        at = ed:lines(v, { ed:ranges(v)[2] })[1] + 1
    end
    S.rows = rows()
    local lines = {}
    for i, f in ipairs(S.rows) do
        local c = compare(ed, f)
        local counts = ""
        if c then
            local add, rem = diff.counts(c.hunks)
            counts = string.format("  +%d -%d", add, rem)
        end
        lines[i] = string.format("%3d  %s%s", f.edits, relative(f.path), counts)
    end
    if #lines == 0 then
        lines[1] = "  (none yet)"
    end
    -- `compare` read files: the float may have closed meanwhile.
    if not alive(ed) then
        return
    end
    ed:set_text(S.list, table.concat(lines, "\n"))
    local v = ed:panel_pane(S.panel, 1)
    at = math.max(1, math.min(at, ed:line_count(v)))
    local spans = ed:line_spans(v, { at - 1 })
    ed:set_ranges(v, { spans[1], spans[1] })
    ed:panel_set(S.panel, { header = #S.rows .. (#S.rows == 1 and " file" or " files") .. " edited by agents" })
    show_diff(ed)
end

local function redraw(ed, keep)
    if alive(ed) then
        ed:task(function(ed)
            draw(ed, keep)
        end)
    end
end

-- ---- Edits coming in ----

local function record(ed, p, tool)
    if type(p) ~= "string" or p == "" then
        return
    end
    if string.sub(p, 1, 1) ~= "/" then
        p = path.join(path.start(), p)
    end
    local f = S.files[p]
    if f == nil then
        f = { path = p, edits = 0, tools = {}, first = time.now() }
        S.files[p] = f
        -- The content before: the open buffer's, now.
        local v = view_of(ed, p)
        if v and ed:len(v) <= 1024 * 1024 then
            f.base = ed:text(v, 0, ed:len(v))
            f.how = "buffer"
        else
            ed:task(function(ed)
                local dir, name = path.parent(p), path.name(p)
                local out = dir and name and git(ed, { "show", ":./" .. name }, dir)
                if out and f.base == nil then
                    f.base = out
                    f.how = "git"
                end
            end)
        end
    end
    f.edits += 1
    f.last = time.now()
    if tool then
        f.tools[tool] = true
    end
    ed:refresh_segments()
end

ed:on("plugin", { name = "agent:edited" }, function(ed, events)
    for _, e in ipairs(events) do
        if type(e.data) == "table" then
            record(ed, e.data.path, e.data.tool)
        end
    end
    redraw(ed, true)
end)

ed:on("plugin", { name = "agent:done" }, function(ed, events)
    -- The agent reloads the files' buffers at its turn's end: signs after.
    ed:after(500, function(ed)
        refresh_signs(ed)
        redraw(ed, true)
    end)
end)

ed:on("view", function(ed, events)
    for _, e in ipairs(events) do
        if e.kind == "view-opened" then
            local ok, p = pcall(ed.path, ed, e.view)
            local f = ok and p and S.files[p]
            if f then
                local v = e.view
                ed:task(function(ed)
                    sign_view(ed, v, f)
                end)
            end
        end
    end
end)

-- The log other agents append to, polled each second.
-- One look at the log: its new whole lines recorded.
local function poll_once(ed)
    local file = log_path(ed)
    local st = ed:fs_stat(file)
    if st and st.size ~= S.log_at then
        local text = ed:fs_read(file)
        if text then
            if #text < S.log_at then
                -- Cleared or replaced: read it from the start.
                S.log_at = 0
            end
            local fresh = string.sub(text, S.log_at + 1)
            -- Only whole lines; a line being written waits.
            local upto = 0
            for line, stop in string.gmatch(fresh, "([^\n]*)\n()") do
                upto = stop - 1
                local ok, e = pcall(json.decode, line)
                if ok and type(e) == "table" then
                    record(ed, e.path or e.file_path, e.tool)
                end
            end
            if upto > 0 then
                S.log_at += upto
                draw(ed, true)
                refresh_signs(ed)
            end
        end
    end
end

local function poll(ed)
    if S.polling or not ed:get("agent-files-log") then
        return
    end
    S.polling = true
    ed:task(function(ed)
        -- The flag is cleared even if this fails, or polling would stop.
        local ok, err = pcall(poll_once, ed)
        S.polling = false
        if not ok then
            error(err, 0)
        end
    end)
end

S.timer = ed:every(1000, poll)
poll(ed)

-- ---- Commands ----

local function open_panel(ed)
    S.panel = ed:panel({
        kind = "float",
        title = "Agent files",
        footer = FOOTER,
        collapse_below = 85,
        panes = {
            { buffer = S.list, width = "40%", primary = true },
            { buffer = S.diff },
        },
        focus = 1,
    })
    ed:set("cursor-line", true, ed:panel_pane(S.panel, 1))
    redraw(ed, false)
end

local function close_panel(ed)
    if S.panel ~= nil then
        pcall(ed.panel_close, ed, S.panel)
    end
    S.panel = nil
end

local actions = {}

function actions.open(ed)
    local f = selected(ed)
    if f == nil then
        return
    end
    close_panel(ed)
    ed:task(function(ed)
        local ok, why = ed:open(f.path)
        if not ok then
            ed:notify("agent-files: " .. tostring(why))
        end
    end)
end

local BOM = "\239\187\191"

function actions.revert(ed)
    local f = selected(ed)
    if f == nil then
        return
    end
    if f.base == nil then
        ed:notify("agent-files: the content before the agent is unknown")
        return
    end
    ed:task(function(ed)
        -- Git's index is not what the file held before the agent if it had
        -- changes not staged: say what the revert writes.
        local question = f.how == "git"
                and ("Revert " .. relative(f.path) .. " to git's index? The agent's edits, and any changes not staged before it, are lost.")
            or ("Revert " .. relative(f.path) .. " to before the agent? Its edits are lost.")
        if not ed:confirm(question) then
            return
        end
        -- A buffer's text has no BOM (the document keeps it apart): the
        -- file keeps the one it has.
        local base = f.base
        local now = ed:fs_read(f.path)
        if f.how == "buffer" and now and string.sub(now, 1, 3) == BOM and string.sub(base, 1, 3) ~= BOM then
            base = BOM .. base
        end
        local ok, why = ed:fs_write(f.path, base)
        if not ok then
            ed:notify("agent-files: " .. tostring(why))
            return
        end
        local v = view_of(ed, f.path)
        if v then
            ed:run("reload-force", f.path)
            -- No longer the agent's: its signs go, as with `x`.
            pcall(ed.unmark, ed, v)
        end
        S.files[f.path] = nil
        ed:notify("agent-files: reverted " .. relative(f.path))
        draw(ed, true)
    end)
end

function actions.forget(ed)
    local f = selected(ed)
    if f == nil then
        return
    end
    S.files[f.path] = nil
    local v = view_of(ed, f.path)
    if v then
        pcall(ed.unmark, ed, v)
    end
    redraw(ed, true)
end

function actions.clear(ed)
    for p in pairs(S.files) do
        local v = view_of(ed, p)
        if v then
            pcall(ed.unmark, ed, v)
        end
    end
    S.files = {}
    ed:task(function(ed)
        -- The log too, so they do not come back.
        ed:fs_write(log_path(ed), "")
        S.log_at = 0
        draw(ed, false)
    end)
end

function actions.refresh(ed)
    refresh_signs(ed)
    redraw(ed, true)
end

function actions.close(ed)
    close_panel(ed)
end

-- Nothing: run by the agent so that this plugin is loaded before the
-- agent's first edit is announced.
function actions.load(ed) end

ed:command("agent-files", "Toggle the files agents edited, with their diffs (space A)", function(ed)
    if alive(ed) then
        close_panel(ed)
    else
        open_panel(ed)
    end
end)

ed:command("agent-files-do", "An agent-files key's action (bound in its panel)", function(ed, arg)
    local f = actions[arg or ""]
    if f then
        f(ed)
    end
end)

ed:bind_local(S.list, "normal", {
    ret = "agent-files-do open",
    r = "agent-files-do revert",
    x = "agent-files-do forget",
    c = "agent-files-do clear",
    R = "agent-files-do refresh",
    q = "agent-files-do close",
    esc = "agent-files-do close",
})

-- The diff follows the cursor.
ed:on("selection", { buffer = S.list }, function(ed)
    if not alive(ed) then
        return
    end
    -- A move while a diff is being made (its files read) shows the row
    -- the cursor ends on: the loop goes again until the cursor stays.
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
end)

-- An edited file says so on the status line.
ed:segment("agent-files", function(ed, v)
    local ok, p = pcall(ed.path, ed, v)
    local f = ok and p and S.files[p]
    if f then
        return "✎ agent"
    end
    return nil
end)

ed:provide("agent-files", {
    files = function(ed)
        local list = {}
        for _, f in ipairs(rows()) do
            list[#list + 1] = { path = f.path, edits = f.edits, known = f.base ~= nil }
        end
        return list
    end,
})
