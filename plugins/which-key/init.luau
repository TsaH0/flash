-- which-key: when a key sequence has been pending for `which-key-ms`, a dock at the
-- bottom lists what may follow it, each key with its command and argument (or
-- "+prefix"), in columns. It follows the sequence as it grows and closes when it
-- ends. It never takes the focus, so the next key goes where it would have gone.

local ed = ...

local S = {
    buf = ed:buffer({ name = "which-key://", text = "", read_only = true }),
    panel = nil,
    rows = 0,
}

-- At most this many rows; more entries are cut, and the last row says so.
local MAX_ROWS = 12
local GAP = 3

local function close(ed)
    if S.panel ~= nil then
        pcall(ed.panel_close, ed, S.panel)
    end
    S.panel = nil
    S.rows = 0
end

local function label(c)
    if c.command then
        return c.arg and c.command .. " " .. c.arg or c.command
    end
    return "+prefix"
end

-- The entries in columns as wide as the widest, filling down then across.
local function layout(next, width)
    local cells = {}
    local widest = 1
    local keys = 1
    for _, c in ipairs(next) do
        keys = math.max(keys, utf8.len(c.key) or #c.key)
    end
    for i, c in ipairs(next) do
        local pad = keys - (utf8.len(c.key) or #c.key)
        local s = c.key .. string.rep(" ", pad) .. "  " .. label(c)
        cells[i] = s
        widest = math.max(widest, utf8.len(s) or #s)
    end
    widest = math.min(widest, math.max(width - GAP, 1))
    local columns = math.max(1, (width + GAP) // (widest + GAP))
    local rows = math.ceil(#cells / columns)
    local more = 0
    if rows > MAX_ROWS then
        more = #cells - (MAX_ROWS - 1) * columns
        rows = MAX_ROWS
    end
    local stride = more > 0 and (rows - 1) or rows
    local lines = {}
    for r = 1, rows do
        local parts = {}
        for col = 1, columns do
            local s = cells[(col - 1) * stride + r]
            if s == nil or (more > 0 and r == rows) then
                break
            end
            if utf8.len(s) and utf8.len(s) > widest then
                s = string.sub(s, 1, utf8.offset(s, widest + 1) - 1)
            end
            local pad = widest - (utf8.len(s) or #s)
            parts[#parts + 1] = s .. string.rep(" ", pad)
        end
        lines[r] = table.concat(parts, string.rep(" ", GAP))
    end
    if more > 0 then
        lines[rows] = "… " .. more .. " more"
    end
    return lines
end

local function show(ed)
    local p = ed:pending()
    if p == nil or #p.next == 0 then
        close(ed)
        return
    end
    local width = ed:screen()
    local lines = layout(p.next, width)
    ed:set_text(S.buf, table.concat(lines, "\n"))
    local title = table.concat(p.keys, " ")
    -- A dock as tall as its rows, resized in place: closing its pane
    -- would end the sequence it shows.
    if S.panel == nil then
        S.panel = ed:panel({
            kind = "dock",
            side = "bottom",
            size = #lines + 2,
            title = title,
            panes = { { buffer = S.buf } },
        })
        S.rows = #lines
    else
        if not pcall(ed.panel_set, ed, S.panel, { title = title, size = #lines + 2 }) then
            S.panel = ed:panel({
                kind = "dock",
                side = "bottom",
                size = #lines + 2,
                title = title,
                panes = { { buffer = S.buf } },
            })
        end
        S.rows = #lines
    end
end

ed:on("pending", function(ed, events)
    if events[#events].active then
        show(ed)
    else
        close(ed)
    end
end)

-- Loaded by the first pending sequence: show it now.
show(ed)
