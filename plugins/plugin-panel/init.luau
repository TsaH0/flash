-- :plugin-panel (Stage 13a-2, design §13), on the platform's own API:
-- one row per plugin (loaded or lazy, its mean cost per entry over the
-- last 1,000 entries, its grants, each default marked), the one shared
-- VM's heap in the header, keys to reload, unload and show a plugin's
-- last error.

local ed = ...

local S = {
    buf = ed:buffer({ name = "plugin-panel://", text = "", read_only = true }),
    panel = nil,
    rows = {},
}

local FOOTER = "[r] Reload  [u] Unload  [e] Last error  [R] Refresh  [q] Close"

local function alive(ed)
    return S.panel ~= nil and (pcall(ed.panel_pane, ed, S.panel, 1))
end

local function grants(list)
    if #list == 0 then
        return "no grants"
    end
    local out = {}
    for _, g in ipairs(list) do
        out[#out + 1] = g.scope .. (g.default and " (default)" or "")
    end
    return table.concat(out, ", ")
end

local function pad(s, n)
    if #s >= n then
        return s .. " "
    end
    return s .. string.rep(" ", n - #s)
end

local function render(ed)
    S.rows = ed:plugins()
    local lines = {}
    for i, p in ipairs(S.rows) do
        local cost = p.state == "lazy" and "-" or string.format("%.1f us", p.cost_us)
        lines[i] = pad(p.name, 16) .. pad(p.state, 8) .. pad(cost, 11) .. grants(p.grants)
            .. (p.error and "  ! error" or "")
    end
    if #lines == 0 then
        lines = { "(no plugins)" }
    end
    ed:set_text(S.buf, table.concat(lines, "\n"))
    ed:panel_set(S.panel, {
        header = string.format("heap %d KiB  %d plugins", math.floor(ed:vm_heap() / 1024), #S.rows),
    })
end

local function selected(ed)
    local v = ed:panel_pane(S.panel, 1)
    local r = ed:ranges(v)
    local line = ed:lines(v, { r[2] })[1] + 1
    return S.rows[line]
end

local function close(ed)
    if S.panel ~= nil then
        pcall(ed.panel_close, ed, S.panel)
    end
    S.panel = nil
end

local actions = {}

function actions.reload(ed)
    local p = selected(ed)
    if p and p.state == "loaded" then
        ed:run("plugin-reload", p.name)
    end
end

function actions.unload(ed)
    local p = selected(ed)
    if p and p.state == "loaded" then
        if p.name == "plugin-panel" then
            close(ed)
        end
        ed:run("plugin-unload", p.name)
    end
end

function actions.error(ed)
    local p = selected(ed)
    if p then
        ed:notify(p.name .. ": " .. (p.error or "no error"))
    end
end

function actions.refresh(ed)
    render(ed)
end

function actions.close(ed)
    close(ed)
end

ed:command("plugin-panel", "Show the plugins: state, cost per key, grants, the VM's heap", function(ed)
    if alive(ed) then
        close(ed)
        return
    end
    S.panel = ed:panel({
        kind = "float",
        title = "Plugins",
        footer = FOOTER,
        collapse_below = 0,
        panes = { { buffer = S.buf, primary = true } },
        focus = 1,
    })
    ed:set("cursor-line", true, ed:panel_pane(S.panel, 1))
    render(ed)
end)

ed:command("plugin-panel-do", "A plugin panel key's action (bound in the panel only)", function(ed, arg)
    if not alive(ed) then
        return
    end
    local act = actions[arg or ""]
    if act then
        act(ed)
        if alive(ed) then
            render(ed)
        end
    end
end)

ed:bind_local(S.buf, "normal", {
    r = "plugin-panel-do reload",
    u = "plugin-panel-do unload",
    e = "plugin-panel-do error",
    R = "plugin-panel-do refresh",
    q = "plugin-panel-do close",
    esc = "plugin-panel-do close",
})
