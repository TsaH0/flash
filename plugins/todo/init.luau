-- todo (Stage 13c D10): TODO, FIXME and NOTE highlighted in the lines on
-- screen (`visible` events, marks in the plugin's namespace), and
-- `space T` to pick one of the buffer's and go to it (`ed:pick`).

local ed = ...
local scan = require("./scan")

-- view -> {first, last} as its last `visible` event said.
local shown = {}

-- Lines read for the picker at a time.
local BATCH = 2000

-- Offsets of lines `first..last` of view `v`, and their text.
local function lines_of(ed, v, first, last)
    local spans = ed:line_spans(v, { first, last })
    local from, to = spans[1], spans[4]
    return from, ed:text(v, from, to)
end

-- Marks the words in lines `first..last` of view `v`: scope -> flat
-- {start, end, ...}, added to `by`.
local function find(ed, v, first, last, by, done)
    local from, text = lines_of(ed, v, first, last)
    local at = from
    for line in string.gmatch(text .. "\n", "([^\n]*)\n") do
        -- A line two views both show is marked once.
        if not done[at] then
            done[at] = true
            for _, w in ipairs(scan.words(line)) do
                local list = by[scan.WORDS[w[1]]]
                list[#list + 1] = at + w[2] - 1
                list[#list + 1] = at + w[3]
            end
        end
        at += #line + 1
    end
end

-- The marks of every view of `v`'s buffer, for the lines each shows.
local function redraw(ed, v)
    local buffer = ed:buffer_of(v)
    ed:unmark(v)
    local by, done = {}, {}
    for _, scope in pairs(scan.WORDS) do
        by[scope] = {}
    end
    for view, lines in pairs(shown) do
        local ok, same = pcall(function()
            return ed:buffer_of(view) == buffer
        end)
        if not ok then
            shown[view] = nil
        elseif same then
            find(ed, view, lines[1], lines[2], by, done)
        end
    end
    for scope, list in pairs(by) do
        if #list > 0 then
            ed:mark(v, list, scope)
        end
    end
end

ed:on("visible", function(ed, events)
    local seen = {}
    for _, e in ipairs(events) do
        shown[e.view] = { e.first, e.last }
        seen[#seen + 1] = e.view
    end
    for _, v in ipairs(seen) do
        redraw(ed, v)
    end
end)

ed:on("view", function(ed, events)
    for _, e in ipairs(events) do
        if e.kind == "view-closed" then
            shown[e.view] = nil
        end
    end
end)

ed:command("todo", "Pick a TODO, FIXME or NOTE of the buffer and go to it", function(ed)
    local v = ed:focus()
    if v == nil then
        return
    end
    local items = {}
    local n = ed:line_count(v)
    for first = 0, n - 1, BATCH do
        local last = math.min(first + BATCH, n) - 1
        local _, text = lines_of(ed, v, first, last)
        local line = first
        for row in string.gmatch(text .. "\n", "([^\n]*)\n") do
            local words = scan.words(row)
            if #words > 0 then
                local w = words[1]
                local s = string.sub(row, w[2])
                items[#items + 1] = {
                    text = string.sub(s, 1, 200),
                    detail = "line " .. (line + 1),
                    line = line,
                    column = w[2] - 1,
                }
            end
            line += 1
        end
    end
    if #items == 0 then
        ed:notify("todo: none in this buffer")
        return
    end
    ed:task(function(ed)
        local item = ed:pick({ title = "TODO", items = items })
        if item == nil then
            return
        end
        local ok, spans = pcall(ed.line_spans, ed, v, { item.line })
        if ok then
            local at = spans[1] + item.column
            ed:set_ranges(v, { at, at })
        end
    end)
end)

-- ---- Jumps (Stage 13e D5): ] n / [ n ----

-- The offsets of every TODO, FIXME and NOTE in view `v`'s buffer, in
-- order (read in batches, as the picker does).
local function offsets(ed, v)
    local out = {}
    local n = ed:line_count(v)
    for first = 0, n - 1, BATCH do
        local last = math.min(first + BATCH, n) - 1
        local at, text = lines_of(ed, v, first, last)
        local line = first
        for row in string.gmatch(text, "([^\n]*)\n?") do
            if line > last then
                break
            end
            for _, w in ipairs(scan.words(row)) do
                out[#out + 1] = at + w[2] - 1
            end
            at += #row + 1
            line += 1
        end
    end
    return out
end

-- To the next (`dir` 1) or previous (-1) word from the cursor, wrapping.
local function jump(ed, dir)
    local v = ed:focus()
    if v == nil then
        return
    end
    local list = offsets(ed, v)
    if #list == 0 then
        ed:notify("todo: none in this buffer")
        return
    end
    local r = ed:ranges(v)
    local here = math.min(r[1], r[2])
    local to = nil
    if dir > 0 then
        for _, o in ipairs(list) do
            if o > here then
                to = o
                break
            end
        end
        to = to or list[1]
    else
        for i = #list, 1, -1 do
            if list[i] < here then
                to = list[i]
                break
            end
        end
        to = to or list[#list]
    end
    ed:set_ranges(v, { to, to })
end

ed:command("todo-next", "Go to the next TODO, FIXME or NOTE of the buffer", function(ed)
    jump(ed, 1)
end)
ed:command("todo-prev", "Go to the previous TODO, FIXME or NOTE of the buffer", function(ed)
    jump(ed, -1)
end)
