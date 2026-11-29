-- Rainbow delimiters (Stage 13e D7): `()`, `[]` and `{}` in the lines on
-- screen (`visible` events) coloured by depth, in the plugin's own marks.
-- The depth at the first line shown comes from the 2,000 lines above it.
-- Brackets in strings and comments count too (the plugin API has no
-- highlight scopes).

local ed = ...

local SCOPES = { "ui.rainbow.1", "ui.rainbow.2", "ui.rainbow.3", "ui.rainbow.4", "ui.rainbow.5", "ui.rainbow.6" }
local OPEN = { ["("] = true, ["["] = true, ["{"] = true }
-- Lines above the screen read for its starting depth, and their bytes.
local LOOKBACK = 2000
local LOOKBACK_BYTES = 512 * 1024

local on = false
-- view -> {first, last}, as its last `visible` event said.
local shown = {}

-- The depth at the start of line `first` of view `v`: the brackets of the
-- lines above, as far back as LOOKBACK (never below 0).
local function depth_before(ed, v, first)
    if first == 0 then
        return 0
    end
    local spans = ed:line_spans(v, { math.max(0, first - LOOKBACK), first - 1 })
    local from, to = spans[1], spans[4]
    if to - from > LOOKBACK_BYTES then
        -- From a line start within the last LOOKBACK_BYTES.
        local line = ed:lines(v, { to - LOOKBACK_BYTES })[1] + 1
        from = ed:line_spans(v, { math.min(line, first - 1) })[1]
    end
    local d = 0
    for c in string.gmatch(ed:text(v, from, to), "[%(%)%[%]{}]") do
        if OPEN[c] then
            d += 1
        else
            d = math.max(d - 1, 0)
        end
    end
    return d
end

-- The brackets of lines `first..last` of view `v`, by scope, added to
-- `by`.
local function find(ed, v, first, last, by)
    local n = ed:line_count(v)
    last = math.min(last, n - 1)
    if first > last then
        return
    end
    local spans = ed:line_spans(v, { first, last })
    local d = depth_before(ed, v, first)
    local start = spans[1]
    for pos, c in string.gmatch(ed:text(v, start, spans[4]), "()([%(%)%[%]{}])") do
        local level
        if OPEN[c] then
            level = d
            d += 1
        else
            d = math.max(d - 1, 0)
            level = d
        end
        local list = by[SCOPES[level % #SCOPES + 1]]
        list[#list + 1] = start + pos - 1
        list[#list + 1] = start + pos
    end
end

-- The marks of `v`'s buffer, for the lines its views show: their ranges
-- merged, so lines two views share are read once and none are left out
-- (review of 13e: two splits from one line, of unequal heights).
local function redraw(ed, v)
    local buffer = ed:buffer_of(v)
    ed:unmark(v)
    if not on then
        return
    end
    local ranges = {}
    for view, lines in pairs(shown) do
        local ok, same = pcall(function()
            return ed:buffer_of(view) == buffer
        end)
        if not ok then
            shown[view] = nil
        elseif same then
            ranges[#ranges + 1] = { lines[1], lines[2] }
        end
    end
    table.sort(ranges, function(a, b)
        return a[1] < b[1]
    end)
    local by = {}
    for _, scope in ipairs(SCOPES) do
        by[scope] = {}
    end
    local cur = nil
    for _, r in ipairs(ranges) do
        if cur ~= nil and r[1] <= cur[2] + 1 then
            cur[2] = math.max(cur[2], r[2])
        else
            if cur ~= nil then
                find(ed, v, cur[1], cur[2], by)
            end
            cur = { r[1], r[2] }
        end
    end
    if cur ~= nil then
        find(ed, v, cur[1], cur[2], by)
    end
    for scope, list in pairs(by) do
        if #list > 0 then
            ed:mark(v, list, scope)
        end
    end
end

-- One redraw per buffer for a batch of events, however many of its views
-- the batch names.
local function redraw_buffers(ed, views)
    local done = {}
    for _, v in ipairs(views) do
        local ok, buffer = pcall(ed.buffer_of, ed, v)
        if ok then
            local seen = false
            for _, b in ipairs(done) do
                if b == buffer then
                    seen = true
                    break
                end
            end
            if not seen then
                done[#done + 1] = buffer
                redraw(ed, v)
            end
        end
    end
end

ed:on("visible", function(ed, events)
    local seen = {}
    for _, e in ipairs(events) do
        shown[e.view] = { e.first, e.last }
        seen[#seen + 1] = e.view
    end
    if on then
        redraw_buffers(ed, seen)
    end
end)

ed:on("view", function(ed, events)
    for _, e in ipairs(events) do
        if e.kind == "view-closed" then
            shown[e.view] = nil
        end
    end
end)

ed:command("rainbow-toggle", "Colour the brackets on screen by depth (on or off)", function(ed)
    on = not on
    local views = {}
    for v in pairs(shown) do
        views[#views + 1] = v
    end
    redraw_buffers(ed, views)
    ed:notify("rainbow " .. (on and "on" or "off"))
end)
