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
-- `by`; a line start already done (another view of the buffer) is skipped.
local function find(ed, v, first, last, by, done)
    local n = ed:line_count(v)
    last = math.min(last, n - 1)
    if first > last then
        return
    end
    local spans = ed:line_spans(v, { first, last })
    if done[spans[1]] then
        return
    end
    done[spans[1]] = true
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

-- The marks of `v`'s buffer, for the lines each of its views shows.
local function redraw(ed, v)
    local buffer = ed:buffer_of(v)
    ed:unmark(v)
    if not on then
        return
    end
    local by, done = {}, {}
    for _, scope in ipairs(SCOPES) do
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
    if on then
        for _, v in ipairs(seen) do
            redraw(ed, v)
        end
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
    for v in pairs(shown) do
        pcall(redraw, ed, v)
    end
    ed:notify("rainbow " .. (on and "on" or "off"))
end)
