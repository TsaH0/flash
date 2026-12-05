-- Terminal panes (Stage 13d-2 D9), on the plugin API only: a shell in a
-- bottom dock, toggled; lazygit in a float. Each is an `ed:terminal`
-- buffer; when its program ends, its panel and buffer go.
--
-- A multiplexer in zellij's keys on Alt (DECISIONS 174): shells as panes
-- beside the other tiles (`A-p n/d/r`, `A-n`) or as tabs in the focused
-- tile (`A-t n`), listed in the buffer picker (`space b`); `A-p x` closes
-- a pane (its tile goes), `A-t x` a tab (its tile stays, showing the
-- previous buffer), `A-p h/j/k/l` and `A-h/j/k/l` move the focus,
-- `A-t h/l` show the previous or next buffer; `C-h/j/k/l` move too. A pane of ours that takes
-- the focus in normal mode goes into the terminal mode, as zellij's do;
-- `C-\` (or `esc esc`) leaves it.

local ed = ...

-- The shell dock and the lazygit float: a terminal buffer and its panel.
local SH = { buf = nil, panel = nil }
local LG = { buf = nil, panel = nil }

-- Shells in tiles (panes and tabs), in opening order, and the number in
-- each one's name ("terminal 2").
local TILED = {}

-- Keys a terminal pane in normal mode takes to go back in.
local BACK_IN = { i = "terminal-enter", a = "terminal-enter", ret = "terminal-enter" }

local function alive(ed, t)
    return t.panel ~= nil and (pcall(ed.panel_pane, ed, t.panel, 1))
end

-- Closes `t`'s panel, and its buffer too when `all`.
local function close(ed, t, all)
    if alive(ed, t) then
        ed:panel_close(t.panel)
    end
    t.panel = nil
    if all and t.buf ~= nil then
        pcall(ed.buffer_close, ed, t.buf)
        t.buf = nil
    end
end

-- Focuses view `v`, a terminal pane, keys going to its program.
local function enter_view(ed, v)
    -- `esc esc` and `C-\` leave; a lone `esc` reaches the program after
    -- `terminal-esc-timeout-ms` (200), a lone `A-p` or `A-t` (prefixes
    -- of the keys above) after `sequence-timeout-ms` (DECISIONS 174).
    ed:terminal_enter(v)
end

-- Focuses pane 1 of `t`'s panel, keys going to its program.
local function enter(ed, t)
    enter_view(ed, ed:panel_pane(t.panel, 1))
end

-- The place of buffer `b` in TILED, if it is one of the tiled shells.
local function tiled_at(b)
    for i, t in ipairs(TILED) do
        if t.buf == b then
            return i
        end
    end
    return nil
end

-- Whether buffer `b` is one of this plugin's terminals.
local function ours(b)
    return b ~= nil and (b == SH.buf or b == LG.buf or tiled_at(b) ~= nil)
end

-- The lowest number no tiled shell's name has.
local function free_number()
    local n = 1
    while true do
        local taken = false
        for _, t in ipairs(TILED) do
            if t.n == n then
                taken = true
                break
            end
        end
        if not taken then
            return n
        end
        n = n + 1
    end
end

-- A new shell, listed, shown at `target` (`ed:show`'s) and entered.
local function open_tiled(ed, target)
    local n = free_number()
    local entry = { n = n, buf = nil }
    entry.buf = ed:terminal({
        cmd = { path.shell() },
        cwd = path.start(),
        title = "terminal " .. n,
        listed = true,
        on_exit = function(ed, code, _, err)
            local i = tiled_at(entry.buf)
            if i ~= nil then
                table.remove(TILED, i)
            end
            -- Already gone when a close ended it.
            pcall(ed.buffer_close, ed, entry.buf)
            if err ~= nil then
                ed:notify("terminal: " .. err)
            end
        end,
    })
    table.insert(TILED, entry)
    ed:bind_local(entry.buf, "normal", BACK_IN)
    local ok, v = pcall(ed.show, ed, entry.buf, { target = target })
    if not ok then
        -- Nowhere to show it: the shell goes rather than run unseen.
        table.remove(TILED, tiled_at(entry.buf))
        pcall(ed.buffer_close, ed, entry.buf)
        error(v, 0)
    end
    enter_view(ed, v)
end

ed:command("terminal-toggle", "Show or hide the shell dock (the same shell while it runs)", function(ed)
    if alive(ed, SH) then
        close(ed, SH, false)
        return
    end
    if SH.buf == nil then
        SH.buf = ed:terminal({
            cmd = { path.shell() },
            cwd = path.start(),
            title = "shell",
            on_exit = function(ed, code, _, err)
                close(ed, SH, true)
                if err ~= nil then
                    ed:notify("terminal: " .. err)
                end
            end,
        })
        ed:bind_local(SH.buf, "normal", BACK_IN)
    end
    SH.panel = ed:panel({ kind = "dock", side = "bottom", size = "30%", title = "terminal", panes = { { buffer = SH.buf } } })
    enter(ed, SH)
end)

ed:command("lazygit", "lazygit in a float; q in lazygit closes it", function(ed)
    if alive(ed, LG) then
        enter(ed, LG)
        return
    end
    LG.buf = ed:terminal({
        cmd = { "lazygit" },
        cwd = path.start(),
        title = "lazygit",
        on_exit = function(ed, code, _, err)
            close(ed, LG, true)
            if err ~= nil then
                ed:notify("lazygit: " .. err)
            elseif code ~= 0 then
                ed:notify("lazygit exited with code " .. tostring(code))
            end
        end,
    })
    -- lazygit's own `esc` (back), at once: no `esc esc` in its pane.
    ed:bind_local(LG.buf, "terminal", { esc = "terminal-esc" })
    ed:bind_local(LG.buf, "normal", BACK_IN)
    LG.panel = ed:panel({ kind = "float", title = "lazygit", panes = { { buffer = LG.buf } } })
    enter(ed, LG)
end)

ed:command("terminal-esc", "Send esc to the focused terminal at once (bound in lazygit's pane)", function(ed)
    if LG.buf ~= nil then
        ed:terminal_send(LG.buf, "\27")
    end
end)

-- ---- Panes and tabs (DECISIONS 174) ----

ed:command("terminal-pane-new", "A shell in a new pane beside or below, whichever is squarer", function(ed)
    open_tiled(ed, "auto")
end)

ed:command("terminal-pane-down", "A shell in a new pane below", function(ed)
    open_tiled(ed, "split")
end)

ed:command("terminal-pane-right", "A shell in a new pane to the right", function(ed)
    open_tiled(ed, "vsplit")
end)

ed:command("terminal-tab-new", "A shell in this tile, as a new buffer (space b lists it)", function(ed)
    open_tiled(ed, "here")
end)

-- The buffer the focused pane shows, if any.
local function focused_buffer(ed)
    local v = ed:focus()
    return v, v ~= nil and ed:buffer_of(v) or nil
end

-- Closes the focused pane: the dock or lazygit with its program, else
-- the tile (its buffer, a shell's included, goes with its last view).
local function close_pane(ed, b)
    if b == SH.buf then
        close(ed, SH, true)
    elseif b == LG.buf then
        close(ed, LG, true)
    else
        ed:run("close-view")
    end
end

ed:command("terminal-pane-close", "Close the focused pane (a shell whose last pane it was ends)", function(ed)
    local v, b = focused_buffer(ed)
    if v ~= nil then
        close_pane(ed, b)
    end
end)

ed:command("terminal-tab-close", "Close the focused shell and every pane of it, else the focused pane", function(ed)
    local v, b = focused_buffer(ed)
    if v == nil then
        return
    end
    local i = tiled_at(b)
    if i ~= nil then
        -- A tab, not a pane: the tile stays and shows the previous
        -- buffer. With none to show, it closes as a pane would (the
        -- last view: Dragon quits), never leaving no view (review of
        -- DECISIONS 174).
        ed:run("goto-previous-buffer")
        -- (The tile may now hold another view, the file's own.)
        local _, now = focused_buffer(ed)
        if now == b then
            close_pane(ed, b)
            return
        end
        table.remove(TILED, i)
        ed:buffer_close(b)
    else
        close_pane(ed, b)
    end
end)

for _, d in ipairs({
    { "left", "to the left" },
    { "down", "below" },
    { "up", "above" },
    { "right", "to the right" },
}) do
    ed:command("terminal-focus-" .. d[1], "Focus the pane " .. d[2], function(ed)
        ed:run("jump-view-" .. d[1])
    end)
end

ed:command("terminal-tab-next", "Show the next buffer in this tile", function(ed)
    ed:run("goto-next-buffer")
end)

ed:command("terminal-tab-previous", "Show the previous buffer in this tile", function(ed)
    ed:run("goto-previous-buffer")
end)

-- A shell whose buffer closed (its last pane closed, `A-t x`) is
-- forgotten at once, its name free again; its exit comes later.
ed:on("buffer", function(ed, events)
    for _, e in ipairs(events) do
        if e.kind == "buffer-closed" then
            local i = tiled_at(e.buffer)
            if i ~= nil then
                table.remove(TILED, i)
            end
        end
    end
end)

-- A pane of ours focused in normal mode (from the buffer picker, a focus
-- move, a close elsewhere) takes keys for its program, as zellij's do.
-- `C-\` there stays in normal mode until the focus leaves and comes back.
ed:on("view-focus", function(ed, events)
    local v = ed:focus()
    if v == nil then
        return
    end
    -- Only the last focus change counts: the focus is there now.
    for i = #events, 1, -1 do
        if events[i].kind == "view-focused" then
            if events[i].view == v and ed:mode_of(v) == "normal" and ours(ed:buffer_of(v)) then
                enter_view(ed, v)
            end
            return
        end
    end
end)
