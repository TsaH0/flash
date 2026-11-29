-- Terminal panes (Stage 13d-2 D9), on the plugin API only: a shell in a
-- bottom dock, toggled; lazygit in a float. Each is an `ed:terminal`
-- buffer; when its program ends, its panel and buffer go.

local ed = ...

-- The shell dock and the lazygit float: a terminal buffer and its panel.
local SH = { buf = nil, panel = nil }
local LG = { buf = nil, panel = nil }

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

-- Focuses pane 1 of `t`'s panel, keys going to its program.
local function enter(ed, t)
    local v = ed:panel_pane(t.panel, 1)
    -- `esc esc` leaves; a lone `esc` reaches the program after 200 ms.
    ed:set("sequence-timeout-ms", 200, v)
    ed:terminal_enter(v)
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
