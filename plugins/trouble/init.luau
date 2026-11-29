-- Trouble (Stage 13e D3): a bottom dock listing diagnostics (of every
-- file a pane shows, or of the focused buffer), the focused buffer's
-- symbols, or its TODOs. `ret` goes to an item, `p` shows it and stays,
-- `r` reads the list again, `q`/`esc` closes. The list follows edits and
-- panes opening or closing, 200 ms after the last.

local ed = ...
local scan = require("./scan")

local S = {
    buf = ed:buffer({ name = "trouble", read_only = true }),
    panel = nil,
    -- "diagnostics", "buffer", "symbols" or "todos".
    mode = nil,
    -- The view the buffer modes read (the focused one when opened).
    source = nil,
    -- One per line of the dock: {view, offset} for an item, {} else.
    rows = {},
    -- The dock's text as last set.
    text = nil,
    timer = nil,
    -- Diagnostics come without an event: read again every second while a
    -- diagnostics list shows.
    poll = nil,
}

local TITLES = {
    diagnostics = "trouble: diagnostics",
    buffer = "trouble: buffer diagnostics",
    symbols = "trouble: symbols",
    todos = "trouble: todos",
}
local SEVERITY = { error = 1, warning = 2, info = 3, hint = 4 }
local LETTER = { error = "E", warning = "W", info = "I", hint = "H" }
local SCOPE = { error = "ui.sign.error", warning = "ui.sign.warning" }

local function alive(ed)
    return S.panel ~= nil and (pcall(ed.panel_pane, ed, S.panel, 1))
end

local function live(ed, v)
    return v ~= nil and (pcall(ed.revision, ed, v))
end

-- `p` from the start directory.
local function rel(p)
    local start = path.start() .. "/"
    if string.sub(p, 1, #start) == start then
        return string.sub(p, #start + 1)
    end
    return p
end

local function first_line(s)
    return string.match(s, "[^\n]*")
end

-- The file views on screen, one per file, by path.
local function file_views(ed)
    local seen, out = {}, {}
    for _, v in ipairs(ed:views()) do
        local p = ed:path(v)
        if p ~= nil and not seen[p] then
            seen[p] = true
            out[#out + 1] = { view = v, path = p }
        end
    end
    table.sort(out, function(a, b)
        return a.path < b.path
    end)
    return out
end

-- Rows of `v`'s diagnostics, under a header naming `p`.
local function diagnostic_rows(ed, v, p, out, marks)
    local list = ed:diagnostics(v)
    if #list == 0 then
        return
    end
    table.sort(list, function(a, b)
        local x, y = SEVERITY[a.severity] or 5, SEVERITY[b.severity] or 5
        if x ~= y then
            return x < y
        end
        return a.start < b.start
    end)
    out[#out + 1] = { text = rel(p) .. "  (" .. #list .. ")" }
    for _, d in ipairs(list) do
        local letter = LETTER[d.severity] or "?"
        out[#out + 1] = {
            text = "  " .. letter .. " " .. (d.line + 1) .. ":" .. (d.col + 1) .. "  " .. first_line(d.message),
            view = v,
            offset = d.start,
            scope = SCOPE[d.severity],
        }
    end
end

-- Lines read at a time when scanning a buffer for TODOs.
local BATCH = 2000

local function todo_rows(ed, v, out)
    local n = ed:line_count(v)
    local first = 0
    while first < n do
        local last = math.min(first + BATCH, n) - 1
        local spans = ed:line_spans(v, { first, last })
        local at = spans[1]
        local text = ed:text(v, at, spans[4])
        local line = first
        for l in string.gmatch(text .. "\n", "([^\n]*)\n") do
            if line > last then
                break
            end
            for _, w in ipairs(scan.words(l)) do
                local rest = string.gsub(string.sub(l, w[3] + 1), "^%s+", "")
                out[#out + 1] = {
                    text = "  " .. w[1] .. " " .. (line + 1) .. ":  " .. rest,
                    view = v,
                    offset = at + w[2] - 1,
                }
            end
            at += #l + 1
            line += 1
        end
        first = last + 1
    end
end

-- The rows of the current mode. Symbols wait for the server (a task).
local function collect(ed)
    local out = {}
    if S.mode == "diagnostics" then
        for _, f in ipairs(file_views(ed)) do
            diagnostic_rows(ed, f.view, f.path, out)
        end
    elseif not live(ed, S.source) then
        return out
    elseif S.mode == "buffer" then
        diagnostic_rows(ed, S.source, ed:path(S.source) or "(no file)", out)
    elseif S.mode == "todos" then
        todo_rows(ed, S.source, out)
    elseif S.mode == "symbols" then
        local list, why = ed:symbols(S.source)
        if list == nil then
            out[#out + 1] = { text = "  " .. tostring(why) }
            return out
        end
        for _, s in ipairs(list) do
            local offset = s.start
            if offset == nil then
                offset = ed:line_spans(S.source, { s.line })[1]
            end
            local indent = s.container and "    " or "  "
            out[#out + 1] = {
                text = indent .. s.kind .. " " .. s.name .. "  :" .. (s.line + 1),
                view = S.source,
                offset = offset,
            }
        end
    end
    return out
end

local function show(ed, rows)
    S.rows = rows
    local texts = {}
    for i, r in ipairs(rows) do
        texts[i] = r.text
    end
    if #rows == 0 then
        texts[1] = "  nothing"
    end
    local text = table.concat(texts, "\n")
    -- Unchanged: no new revision, so no event to refresh on again.
    if text == S.text then
        return
    end
    S.text = text
    ed:set_text(S.buf, text)
    if not alive(ed) then
        return
    end
    local pane = ed:panel_pane(S.panel, 1)
    ed:unmark(pane)
    local by = {}
    local at = 0
    for _, r in ipairs(rows) do
        if r.scope then
            local list = by[r.scope] or {}
            list[#list + 1] = at + 2
            list[#list + 1] = at + 3
            by[r.scope] = list
        end
        at += #r.text + 1
    end
    for scope, list in pairs(by) do
        ed:mark(pane, list, scope)
    end
end

-- Reads the list again and shows it, keeping the cursor's row.
local function refresh(ed)
    ed:task(function(ed)
        local rows = collect(ed)
        if S.mode == nil then
            return
        end
        local row = 1
        if alive(ed) then
            local pane = ed:panel_pane(S.panel, 1)
            row = ed:lines(pane, { ed:ranges(pane)[2] })[1] + 1
        end
        show(ed, rows)
        if alive(ed) then
            local pane = ed:panel_pane(S.panel, 1)
            row = math.min(row, math.max(1, #rows))
            local spans = ed:line_spans(pane, { row - 1 })
            ed:set_ranges(pane, { spans[1], spans[1] })
        end
    end)
end

local function close(ed)
    if alive(ed) then
        ed:panel_close(S.panel)
    end
    if S.poll then
        S.poll:cancel()
    end
    S.panel, S.mode, S.poll = nil, nil, nil
end

-- Shows `mode`'s list, or closes the dock if it shows that list already.
local function toggle(ed, mode)
    if alive(ed) and S.mode == mode then
        close(ed)
        return
    end
    local focus = ed:focus()
    if not alive(ed) or (focus ~= nil and ed:path(focus) ~= nil) then
        S.source = focus
    end
    S.mode = mode
    if alive(ed) then
        ed:panel_set(S.panel, { title = TITLES[mode] })
    else
        S.panel = ed:panel({
            kind = "dock",
            side = "bottom",
            size = "30%",
            title = TITLES[mode],
            panes = { { buffer = S.buf } },
            -- The symbols list leaves the focus where it was (as the
            -- owner's `focus=false`).
            focus = mode ~= "symbols" and 1 or nil,
        })
        ed:set("cursor-line", true, ed:panel_pane(S.panel, 1))
    end
    if S.poll then
        S.poll:cancel()
        S.poll = nil
    end
    if mode == "diagnostics" or mode == "buffer" then
        S.poll = ed:every(1000, function(ed)
            if alive(ed) then
                refresh(ed)
            end
        end)
    end
    S.text = nil
    refresh(ed)
end

for mode, doc in pairs({
    diagnostics = "Toggle a dock of the diagnostics of every file a pane shows",
    buffer = "Toggle a dock of the focused buffer's diagnostics",
    symbols = "Toggle a dock of the focused buffer's symbols (its language server's)",
    todos = "Toggle a dock of the focused buffer's TODO, FIXME and NOTE",
}) do
    ed:command("trouble-" .. mode, doc, function(ed)
        toggle(ed, mode)
    end)
end

-- The dock's row under the cursor, if an item.
local function current(ed)
    if not alive(ed) then
        return nil
    end
    local pane = ed:panel_pane(S.panel, 1)
    local row = S.rows[ed:lines(pane, { ed:ranges(pane)[2] })[1] + 1]
    if row == nil or row.view == nil then
        return nil
    end
    if not live(ed, row.view) then
        ed:notify("trouble: that pane closed")
        return nil
    end
    return row
end

ed:command("trouble-jump", "Go to the dock's item under the cursor (bound in the dock)", function(ed)
    local row = current(ed)
    if row then
        ed:set_ranges(row.view, { row.offset, row.offset })
        ed:set_focus(row.view)
    end
end)

ed:command("trouble-preview", "Show the dock's item under the cursor, staying in the dock (bound in the dock)", function(ed)
    local row = current(ed)
    if row then
        ed:set_ranges(row.view, { row.offset, row.offset })
    end
end)

ed:command("trouble-refresh", "Read the dock's list again (bound in the dock)", function(ed)
    refresh(ed)
end)

ed:command("trouble-close", "Close the trouble dock", function(ed)
    close(ed)
end)

-- Edits and panes opening or closing: the list again, 200 ms after the
-- last (the dock's own buffer does not count).
ed:on("document,view", function(ed, events)
    if not alive(ed) then
        return
    end
    if S.timer then
        S.timer:cancel()
    end
    S.timer = ed:after(200, function(ed)
        S.timer = nil
        if alive(ed) then
            refresh(ed)
        end
    end)
end)

-- The dock's own keys (after their commands exist).
ed:bind_local(S.buf, "normal", {
    ret = "trouble-jump",
    p = "trouble-preview",
    r = "trouble-refresh",
    q = "trouble-close",
    esc = "trouble-close",
})
