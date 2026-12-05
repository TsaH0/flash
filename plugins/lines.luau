-- lines: a line-wise editing mode, written entirely as a plugin (Stage
-- 12c, DECISIONS 147).
--
-- `space l` in normal mode enters it, selecting the lines of every
-- selection. There:
--   j / k      move each selection to the next / previous line (a count
--              moves that many)
--   x          extend each selection one line down (a count: that many)
--   J / K      move the selected lines down / up, as one undo step
--   d / y      delete / copy (Dragon's own commands)
--   u          undo
--   i          insert mode; esc: normal mode; `:` the command line
-- The lines a move just moved are highlighted until the next move, unless
-- the option `lines-highlight` is off.
--
-- It works on whole selections at once: one `ranges`, one `lines` and one
-- `line_spans` call per command, and one `propose` per move; never a call
-- per character.
--
-- Load it from your init script: `ed:load_plugin("lines.luau")`.
local ed = ...

ed:option({
    name = "lines-highlight",
    doc = "Highlight the lines a lines-mode move just moved.",
    kind = "bool",
    default = true,
})
ed:mode("lines", { cursor = "block" })

-- The last real line: the empty line after a final newline is not one.
local function last_line(ed, v)
    local last = ed:line_count(v) - 1
    if last > 0 then
        local span = ed:line_spans(v, { last })
        if span[1] == span[2] then
            return last - 1
        end
    end
    return last
end

-- Each range's first and last line, in order: { {first, last}, ... }.
local function range_lines(ed, v)
    local r = ed:ranges(v)
    local offsets = {}
    for i = 1, #r, 2 do
        local lo, hi = math.min(r[i], r[i + 1]), math.max(r[i], r[i + 1])
        offsets[#offsets + 1] = lo
        offsets[#offsets + 1] = hi > lo and hi - 1 or lo
    end
    local lines = ed:lines(v, offsets)
    local out = {}
    for i = 1, #lines, 2 do
        out[#out + 1] = { lines[i], lines[i + 1] }
    end
    return out
end

-- Selects lines `first..last` for each entry of `spans`, keeping the
-- primary selection where it was.
local function select_lines(ed, v, spans)
    local ask = {}
    for _, s in ipairs(spans) do
        ask[#ask + 1] = s[1]
        ask[#ask + 1] = s[2]
    end
    local at = ed:line_spans(v, ask)
    local flat = {}
    for i = 1, #at, 4 do
        flat[#flat + 1] = at[i] -- start of the first line
        flat[#flat + 1] = at[i + 3] -- end of the last line
    end
    -- The same ranges, in order: the primary stays the one it was.
    ed:set_ranges(v, flat, ed:primary(v))
    return flat
end

local function clamp(n, lo, hi)
    return math.max(lo, math.min(hi, n))
end

ed:command("lines-enter", "Enter the lines mode, selecting whole lines.", function(ed)
    local v = ed:focus()
    ed:set_mode(v, "lines")
    select_lines(ed, v, range_lines(ed, v))
end)

ed:command("lines-down", "Move each selection down a line.", function(ed, _, count)
    local v = ed:focus()
    local last = last_line(ed, v)
    local spans = {}
    for _, s in ipairs(range_lines(ed, v)) do
        local line = clamp(s[2] + (count or 1), 0, last)
        spans[#spans + 1] = { line, line }
    end
    select_lines(ed, v, spans)
end)

ed:command("lines-up", "Move each selection up a line.", function(ed, _, count)
    local v = ed:focus()
    local spans = {}
    for _, s in ipairs(range_lines(ed, v)) do
        local line = math.max(0, s[1] - (count or 1))
        spans[#spans + 1] = { line, line }
    end
    select_lines(ed, v, spans)
end)

ed:command("lines-extend", "Extend each selection a line down.", function(ed, _, count)
    local v = ed:focus()
    local last = last_line(ed, v)
    local spans = {}
    for _, s in ipairs(range_lines(ed, v)) do
        spans[#spans + 1] = { s[1], clamp(s[2] + (count or 1), 0, last) }
    end
    select_lines(ed, v, spans)
end)

-- The line ending `text` ends with, or nil.
local function ending(text)
    if text:sub(-2) == "\r\n" then
        return "\r\n"
    elseif text:sub(-1) == "\n" then
        return "\n"
    end
    return nil
end

local function strip(text)
    local e = ending(text)
    return e and text:sub(1, #text - #e) or text
end

-- Moves every selected line one line `dir` (-1 up, 1 down): contiguous
-- lines move as one block, each swapping with the line beside it. If any
-- block cannot move, nothing does.
local function move(ed, dir)
    local v = ed:focus()
    local last = last_line(ed, v)
    local lines = range_lines(ed, v)
    -- Blocks of adjacent or overlapping selected lines, in order.
    local sorted = table.clone(lines)
    table.sort(sorted, function(a, b)
        return a[1] < b[1]
    end)
    local blocks = {}
    for _, s in ipairs(sorted) do
        local b = blocks[#blocks]
        if b and s[1] <= b[2] + 1 then
            b[2] = math.max(b[2], s[2])
        else
            blocks[#blocks + 1] = { s[1], s[2] }
        end
    end
    for _, b in ipairs(blocks) do
        if (dir < 0 and b[1] == 0) or (dir > 0 and b[2] >= last) then
            return
        end
    end
    -- Each block's region is the block and the neighbour line it swaps
    -- with: two parts, `a` then `b`, split where the second begins (up:
    -- the neighbour, then the block; down: the block, then the
    -- neighbour). A move swaps them.
    local ask = {}
    for _, b in ipairs(blocks) do
        if dir < 0 then
            ask[#ask + 1] = b[1] - 1 -- the region's first line
            ask[#ask + 1] = b[1] -- the second part's first line
            ask[#ask + 1] = b[2] -- the region's last line
        else
            ask[#ask + 1] = b[1]
            ask[#ask + 1] = b[2] + 1
            ask[#ask + 1] = b[2] + 1
        end
    end
    local at = ed:line_spans(v, ask)
    local edits = {}
    for i = 1, #at, 6 do
        local from, mid, to = at[i], at[i + 2], at[i + 5]
        local a, b = ed:text(v, from, mid), ed:text(v, mid, to)
        -- `b` ends the region; at the end of a file without a final
        -- newline it has none, and the line that becomes last loses its.
        if not ending(b) then
            b = b .. (ending(a) or "\n")
            a = strip(a)
        end
        edits[#edits + 1] = from
        edits[#edits + 1] = to
        edits[#edits + 1] = b .. a
    end
    ed:propose(v, ed:revision(v), edits)
    local moved = {}
    for _, s in ipairs(lines) do
        moved[#moved + 1] = { s[1] + dir, s[2] + dir }
    end
    local flat = select_lines(ed, v, moved)
    if ed:get("lines-highlight") then
        ed:unmark(v)
        ed:mark(v, flat, "ui.yank")
        ed:state(v, "highlight", "fresh")
    end
end

ed:command("lines-move-down", "Move the selected lines down a line.", function(ed)
    move(ed, 1)
end)

ed:command("lines-move-up", "Move the selected lines up a line.", function(ed)
    move(ed, -1)
end)

ed:command("lines-leave", "Leave the lines mode.", function(ed)
    ed:set_mode(ed:focus(), "normal")
end)

-- The highlight goes at the next selection change or mode change after
-- the move's own (which only marks it shown).
ed:on("selection,mode", function(ed)
    local v = ed:focus()
    if v == nil then
        return
    end
    local h = ed:state(v, "highlight")
    if h == "fresh" then
        ed:state(v, "highlight", "shown")
    elseif h == "shown" then
        ed:unmark(v)
        ed:clear_state(v, "highlight")
    end
end)

ed:bind("normal", { ["space l"] = "lines-enter" })
local keys = {
    j = "lines-down",
    k = "lines-up",
    x = "lines-extend",
    J = "lines-move-down",
    K = "lines-move-up",
    d = "delete-selection",
    y = "copy",
    u = "undo",
    i = "insert-mode",
    esc = "lines-leave",
    [":"] = "command-line",
}
for digit = 0, 9 do
    keys[tostring(digit)] = "count " .. digit
end
ed:bind("lines", keys)
