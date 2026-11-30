-- Noctalia's live colors (Stage 13d D5), as the owner's Neovim
-- `theme.lua`: the generated palette applied as this plugin's theme
-- layer, again 150 ms after the palette file changes and when the
-- terminal regains the focus; a palette caught mid-write keeps the last
-- good colors. `:noctalia-reload` forces it.

local ed = ...
local palette = require("./palette")

ed:option{
    name = "noctalia-palette",
    doc = "The generated Noctalia palette (lines key = \"#rrggbb\")",
    kind = "string",
    default = "~/.config/nvim/lua/noctalia/palette.lua",
    max_len = 4096,
}

-- The palette file's absolute path.
local function file(ed): string
    local p = ed:get("noctalia-palette")
    if string.sub(p, 1, 2) == "~/" then
        return path.join(path.home(), string.sub(p, 3))
    end
    return p
end

-- The text last applied, so an unchanged file does nothing.
local applied: string? = nil
local pending = nil
local watched: string? = nil
local watch = nil

-- (Each call takes the handle of the entry it runs in: a handle is valid
-- only during its own entry.)
local function apply(ed, force: boolean)
    ed:task(function(ed)
        local text, why = ed:fs_read(file(ed), { max_bytes = 65536 })
        if not text then
            ed:notify("noctalia: " .. file(ed) .. ": " .. tostring(why))
            return
        end
        if text == applied and not force then
            return
        end
        local c, missing = palette.parse(text)
        if not c then
            -- Mid-write: the next change event applies the whole file.
            if force then
                ed:notify("noctalia: the palette has no " .. tostring(missing))
            end
            return
        end
        ed:theme(palette.scopes(c))
        applied = text
    end)
end

-- Applies again 150 ms after the last of a burst of changes.
local function soon(ed)
    if pending then
        pending:cancel()
    end
    pending = ed:after(150, function(ed)
        pending = nil
        apply(ed, false)
    end)
end

-- Watches the palette's directory for it (a rename over it included).
local function rewatch(ed)
    local f = file(ed)
    if watched == f then
        return
    end
    if watch then
        watch:cancel()
    end
    watched = f
    local name = path.name(f)
    watch = ed:watch(path.parent(f), function(ed, events)
        for _, e in events do
            if e.kind == "error" then
                watch, watched = nil, nil
                return
            end
            if e.kind == "overflow" or path.name(e.path) == name then
                soon(ed)
                return
            end
        end
    end)
end

ed:command("noctalia-reload", "Read the Noctalia palette again and apply it", function(ed)
    rewatch(ed)
    apply(ed, true)
end)
ed:on("focus", function(ed, events)
    for _, e in events do
        if e.kind == "focus-gained" then
            apply(ed, false)
        end
    end
end)

rewatch(ed)
apply(ed, false)
