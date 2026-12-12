-- The file explorer on `space e` (Stage 13a-2; design "Explorer (13a)"),
-- built only on the plugin API: a full-screen panel of three panes, as
-- yazi's, files through the explorer's grants (by default fs.read,
-- fs.write, fs.trash and open under ~), every wait in a task so typing
-- never blocks.

local ed = ...
local list = require("./list")
local view = require("./view")

-- One explorer at a time; its buffers live as long as the plugin.
local S = {
    bufs = view.buffers(ed),
    panel = nil,
    dir = nil,
    entries = {},
    shown = {},
    parent_entries = {},
    placeholder = nil,
    hidden = false,
    filter = nil,
    -- Marked entries, by path; the yanked or cut paths.
    marks = {},
    clip = nil,
    -- One preview task at a time; `again` asks it to run once more.
    previewing = false,
    again = false,
}

local function alive(ed)
    return view.alive(ed, S.panel)
end

local function current(ed)
    return ed:panel_pane(S.panel, 2)
end

-- The entry under the cursor, and its index.
local function selected(ed)
    if #S.shown == 0 then
        return nil, 0
    end
    local i = view.line(ed, current(ed))
    return S.shown[i], i
end

local function set_preview(ed, text)
    ed:set_text(S.bufs.preview, text)
end

-- The preview of the selected entry: a directory's listing, a file's
-- start, or why not. In a task.
local function preview(ed)
    local e = selected(ed)
    if e == nil then
        set_preview(ed, "")
        return
    end
    if e.kind == "dir" then
        local entries, err = ed:fs_list(e.path, { hidden = S.hidden })
        if not alive(ed) then
            return
        end
        if entries == nil then
            set_preview(ed, "  (" .. err .. ")")
            return
        end
        local rows = list.rows(entries, {})
        if #rows == 0 then
            rows = { "  (empty)" }
        end
        set_preview(ed, table.concat(rows, "\n", 1, math.min(#rows, 500)))
        return
    end
    local text, why = ed:fs_read(e.path, { max_bytes = 64 * 1024 })
    if not alive(ed) then
        return
    end
    if text == nil then
        set_preview(ed, "  (" .. why .. ", " .. list.human(e.size) .. ")")
    else
        set_preview(ed, text)
    end
end

-- Runs `preview` in a task, coalescing quick moves into one more run.
local function refresh_preview(ed)
    if S.previewing then
        S.again = true
        return
    end
    S.previewing = true
    ed:task(function(ed)
        repeat
            S.again = false
            local ok, err = pcall(preview, ed)
            if not ok and alive(ed) then
                set_preview(ed, "  (" .. tostring(err) .. ")")
            end
        until not S.again or not alive(ed)
        S.previewing = false
    end)
end

-- Lists `dir` into the panes, the cursor on `select` (a name or a path)
-- if it is there. In a task. A directory that cannot be read shows a
-- placeholder and says why; its parent is still listed, so `h` works.
local function load(ed, dir, select)
    S.load_gen = (S.load_gen or 0) + 1
    local gen = S.load_gen
    local entries, err = ed:fs_list(dir, { hidden = S.hidden })
    if not alive(ed) or gen ~= S.load_gen then
        return
    end
    S.dir = dir
    if entries == nil then
        S.entries = {}
        S.placeholder = "  (cannot read: " .. err .. ")"
        ed:notify("explorer: " .. err)
    else
        S.entries = entries
        S.placeholder = nil
    end
    S.shown = list.visible(S.entries, S.filter)
    local parent = path.parent(dir)
    S.parent_entries = {}
    if parent ~= dir then
        S.parent_entries = ed:fs_list(parent, { hidden = S.hidden }) or {}
        if not alive(ed) or gen ~= S.load_gen then
            return
        end
    end
    view.render(ed, S, list.find(S.shown, select))
    refresh_preview(ed)
end

local function reload(ed, select)
    local e = selected(ed)
    local name = select or (e and e.name)
    ed:task(function(ed)
        load(ed, S.dir, name)
    end)
end

local function close(ed)
    if S.panel ~= nil then
        pcall(ed.panel_close, ed, S.panel)
    end
    S.panel = nil
    S.filter = nil
    S.marks = {}
end

local function open(ed)
    local from = ed:focus()
    local file = from and ed:path(from)
    local dir = file and path.parent(file) or path.start()
    S.panel = view.open(ed, S.bufs)
    S.dir = dir
    S.shown = {}
    S.parent_entries = {}
    view.header(ed, S)
    ed:task(function(ed)
        load(ed, dir, file and path.name(file))
    end)
end

-- Closes the explorer and opens `p` where it was asked (`target`).
local function open_file(ed, p, target)
    close(ed)
    ed:task(function(ed)
        local ok, err = ed:open(p, { target = target })
        if not ok then
            ed:notify("explorer: " .. err)
        end
    end)
end

-- Reports the first error of a batch, or what was done.
local function report(ed, done, errors)
    if #errors > 0 then
        ed:notify("explorer: " .. errors[1] .. (#errors > 1 and (" (and " .. (#errors - 1) .. " more)") or ""))
    else
        ed:notify(done)
    end
end

local function plural(n, what)
    return n .. " " .. what .. (n == 1 and "" or "s")
end

-- The explorer's keys, by action (bound on its current pane).
local actions = {}

function actions.enter(ed)
    local e = selected(ed)
    if e == nil then
        return
    end
    if e.kind == "dir" then
        S.filter = nil
        ed:task(function(ed)
            load(ed, e.path, nil)
        end)
    else
        open_file(ed, e.path, "here")
    end
end

function actions.split(ed)
    local e = selected(ed)
    if e and e.kind ~= "dir" then
        open_file(ed, e.path, "split")
    end
end

function actions.vsplit(ed)
    local e = selected(ed)
    if e and e.kind ~= "dir" then
        open_file(ed, e.path, "vsplit")
    end
end

function actions.parent(ed)
    local dir = S.dir
    local parent = path.parent(dir)
    if parent == dir then
        return
    end
    S.filter = nil
    ed:task(function(ed)
        load(ed, parent, path.name(dir))
    end)
end

function actions.home(ed)
    S.filter = nil
    ed:task(function(ed)
        load(ed, path.home(), nil)
    end)
end

function actions.hidden(ed)
    S.hidden = not S.hidden
    ed:notify(S.hidden and "explorer: hidden files shown" or "explorer: hidden files hidden")
    reload(ed)
end

function actions.refresh(ed)
    reload(ed)
end

function actions.filter(ed)
    ed:task(function(ed)
        local f = ed:input({ prompt = "Filter: ", default = S.filter or "" })
        if f == nil or not alive(ed) then
            return
        end
        S.filter = (f ~= "" and f) or nil
        S.shown = list.visible(S.entries, S.filter)
        view.render(ed, S, 1)
        refresh_preview(ed)
    end)
end

function actions.create(ed)
    ed:task(function(ed)
        local name = ed:input({ prompt = "Create (a name ending in / is a directory): " })
        if name == nil or name == "" or not alive(ed) then
            return
        end
        local target = string.sub(name, 1, 1) == "/" and name or path.join(S.dir, name)
        local ok, err
        if string.sub(name, -1) == "/" then
            ok, err = ed:fs_mkdir(target)
        else
            ok, err = ed:fs_mkdir(path.parent(target))
            if ok then
                ok, err = ed:fs_create(target)
            end
        end
        if not ok then
            ed:notify("explorer: " .. err)
        end
        local first = string.match(name, "^([^/]+)")
        if alive(ed) then
            load(ed, S.dir, first)
        end
    end)
end

function actions.rename(ed)
    local e = selected(ed)
    if e == nil then
        return
    end
    ed:task(function(ed)
        local name = ed:input({ prompt = "Rename to: ", default = e.name })
        if name == nil or name == "" or name == e.name or not alive(ed) then
            return
        end
        local to = string.sub(name, 1, 1) == "/" and name or path.join(S.dir, name)
        local ok, err = ed:fs_rename(e.path, to)
        if not ok then
            ed:notify("explorer: " .. err)
        end
        if alive(ed) then
            load(ed, S.dir, string.match(name, "^([^/]+)"))
        end
    end)
end

function actions.mark(ed)
    local e, i = selected(ed)
    if e == nil then
        return
    end
    S.marks[e.path] = not S.marks[e.path] or nil
    view.render(ed, S, math.min(i + 1, #S.shown))
end

local function take(ed, op)
    local e = selected(ed)
    local items = list.targets(S.shown, S.marks, e)
    if #items == 0 then
        return
    end
    S.clip = { op = op, items = items }
    S.marks = {}
    local _, i = selected(ed)
    view.render(ed, S, i)
    ed:notify("explorer: " .. plural(#items, "item") .. (op == "copy" and " yanked" or " cut"))
end

function actions.yank(ed)
    take(ed, "copy")
end

function actions.cut(ed)
    take(ed, "cut")
end

function actions.paste(ed)
    local clip = S.clip
    if clip == nil then
        ed:notify("explorer: nothing yanked")
        return
    end
    local dir = S.dir
    ed:task(function(ed)
        local errors, done = {}, 0
        for _, item in ipairs(clip.items) do
            local target = path.join(dir, path.name(item))
            local ok, err
            if clip.op == "copy" then
                ok, err = ed:fs_copy(item, target)
            elseif item ~= target then
                ok, err = ed:fs_rename(item, target)
            else
                ok = true
            end
            if ok then
                done = done + 1
            else
                errors[#errors + 1] = err
            end
        end
        if clip.op == "cut" then
            S.clip = nil
        end
        report(ed, "explorer: " .. plural(done, "item") .. " pasted", errors)
        if alive(ed) then
            load(ed, S.dir, path.name(clip.items[1]))
        end
    end)
end

-- Trashes or deletes the marked entries (or the selected one), asking.
local function remove(ed, permanently)
    local e = selected(ed)
    local items = list.targets(S.shown, S.marks, e)
    if #items == 0 then
        return
    end
    local what = #items == 1 and (e and e.name or path.name(items[1])) or plural(#items, "item")
    ed:task(function(ed)
        local question = permanently and ("Delete " .. what .. " permanently?")
            or ("Move " .. what .. " to the trash?")
        if not ed:confirm(question) then
            return
        end
        local errors, done = {}, 0
        for _, item in ipairs(items) do
            local ok, err
            if permanently then
                ok, err = ed:fs_remove(item, { recursive = true })
            else
                ok, err = ed:fs_trash(item)
            end
            if ok then
                done = done + 1
                S.marks[item] = nil
            else
                errors[#errors + 1] = err
            end
        end
        report(
            ed,
            "explorer: " .. plural(done, "item") .. (permanently and " deleted" or " trashed"),
            errors
        )
        if alive(ed) then
            load(ed, S.dir, nil)
        end
    end)
end

function actions.trash(ed)
    remove(ed, false)
end

function actions.delete(ed)
    remove(ed, true)
end

function actions.path(ed)
    local e = selected(ed)
    if e == nil then
        return
    end
    local ok, err = pcall(ed.clipboard, ed, e.path)
    if ok then
        ed:notify("explorer: copied " .. e.path)
    else
        ed:notify("explorer: " .. tostring(err))
    end
end

function actions.close(ed)
    close(ed)
end

function actions.keys(ed)
    set_preview(ed, view.KEYS)
end

ed:command("explorer", "Toggle the file explorer at the focused file's directory", function(ed)
    if alive(ed) then
        close(ed)
    else
        S.panel = nil
        open(ed)
    end
end)

ed:command("explorer-do", "An explorer key's action (bound in the explorer only)", function(ed, arg)
    if not alive(ed) then
        return
    end
    local act = actions[arg or ""]
    if act == nil then
        ed:notify("explorer: no action " .. tostring(arg))
        return
    end
    act(ed)
end)

-- The keys of the current pane (spec table), over the normal mode's.
local keys = {
    l = "enter",
    right = "enter",
    ret = "enter",
    h = "parent",
    left = "parent",
    minus = "parent",
    ["C-s"] = "split",
    ["C-v"] = "vsplit",
    ["."] = "hidden",
    ["/"] = "filter",
    R = "refresh",
    a = "create",
    r = "rename",
    space = "mark",
    y = "yank",
    x = "cut",
    p = "paste",
    d = "trash",
    D = "delete",
    Y = "path",
    ["~"] = "home",
    q = "close",
    esc = "close",
    ["?"] = "keys",
}
-- `space` marks at once: a local key hides the leader's `space …`
-- sequences in this pane, so `space e` does not close from inside it
-- (`q` and `esc` do).
local binds = {}
for k, action in pairs(keys) do
    binds[k] = "explorer-do " .. action
end
ed:bind_local(S.bufs.current, "normal", binds)

-- The header's n/m and the preview follow the cursor.
ed:on("selection", { buffer = S.bufs.current }, function(ed)
    if alive(ed) and S.dir ~= nil then
        view.header(ed, S)
        refresh_preview(ed)
    end
end)
