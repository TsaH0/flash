-- Map the generated Noctalia `palette.lua` (lines `key = "#rrggbb",`)
-- onto Flash's UI and syntax scopes.

local M = {}

-- Required keys. Newer generators also provide `lowest` and `highest`;
-- older palette files still load using the fallbacks below.
M.KEYS = {
    "bg", "fg", "muted", "outline", "border", "surface", "low", "high",
    "primary", "on_primary", "primary_container", "on_primary_container",
    "secondary", "on_secondary", "tertiary", "on_tertiary", "error", "on_error",
    "green", "yellow", "blue", "magenta", "cyan",
}

-- The palette in `text`, or nil and the first key missing or malformed.
function M.parse(text: string): ({ [string]: string }?, string?)
    local c = {}
    for key, value in string.gmatch(text, "([%w_]+)%s*=%s*\"(#%x%x%x%x%x%x)\"") do
        c[key] = string.lower(value)
    end
    for _, key in M.KEYS do
        if c[key] == nil then
            return nil, key
        end
    end
    return c, nil
end

-- Move from `base` toward `target`; a negative amount extends the ramp
-- in the opposite direction, clamping each channel at the RGB limits.
local function tone(base: string, target: string, amount: number): string
    local out = "#"
    for i = 2, 6, 2 do
        local b = tonumber(string.sub(base, i, i + 1), 16)
        local t = tonumber(string.sub(target, i, i + 1), 16)
        local channel = math.floor(b + (t - b) * amount + 0.5)
        out ..= string.format("%02x", math.clamp(channel, 0, 255))
    end
    return out
end

-- Flash's scopes for palette `c`.
function M.scopes(c: { [string]: string })
    local function s(fg: string?, bg: string?, ...: string)
        return { fg = fg, bg = bg, modifiers = { ... } }
    end
    -- Match Mitos's noctalia-pure surface hierarchy.
    local lowest = c.lowest or c.bg
    local highest = c.highest or tone(c.high, c.surface, -1)
    local selected = s(c.on_primary_container, c.primary_container, "bold")
    return {
        ["ui.text"] = s(c.fg, lowest),
        ["ui.selection"] = s(nil, highest),
        ["ui.selection.primary"] = s(c.on_primary_container, c.primary_container),
        ["ui.cursor"] = s(c.on_primary, c.primary),
        ["ui.search"] = s(c.on_secondary, c.secondary),
        ["ui.yank"] = s(c.on_tertiary, c.tertiary),
        ["ui.cursor-word"] = s(nil, c.surface),
        ["ui.panel.border"] = s(c.outline, c.surface),
        ["ui.panel.title"] = s(c.primary, c.surface, "bold"),
        ["ui.panel.footer"] = s(c.outline, c.surface),
        ["ui.cursor-line"] = s(nil, c.low),
        ["ui.sign.added"] = s(c.green),
        ["ui.sign.changed"] = s(c.primary),
        ["ui.sign.removed"] = s(c.error),
        ["ui.sign.error"] = s(c.error),
        ["ui.sign.warning"] = s(c.yellow),
        ["ui.virtual-text"] = s(c.outline, nil, "italic"),
        ["ui.line.highlight"] = s(nil, c.surface),
        ["ui.block.header"] = s(nil, c.surface),
        ["ui.block.title"] = s(c.primary, nil, "bold"),
        ["ui.toast"] = s(c.fg, c.surface),
        ["ui.todo"] = s(c.on_primary, c.primary, "bold"),
        ["ui.todo.fixme"] = s(c.on_error, c.error, "bold"),
        ["ui.todo.note"] = s(c.primary, nil, "bold"),
        ["ui.compile.error"] = s(c.error, nil, "underline"),
        ["ui.compile.current"] = s(c.error, nil, "bold", "underline"),
        ["ui.statusline"] = s(c.muted, c.surface),
        ["ui.prompt"] = s(c.fg, lowest),
        ["ui.prompt.label"] = s(c.primary, lowest),
        ["ui.minibuffer.selected"] = selected,
        ["ui.directory"] = s(c.tertiary),
        ["ui.separator"] = s(c.border),
        ["ui.popup"] = s(c.fg, c.surface),
        ["ui.popup.selected"] = selected,
        ["ui.popup.border"] = s(c.outline, c.surface),
        ["ui.toast.border"] = s(c.outline, c.surface),
        ["ui.linenr"] = s(c.outline, lowest),
        ["ui.linenr.selected"] = s(c.primary, lowest, "bold"),
        ["ui.virtual.jump-label"] = s(c.on_tertiary, c.tertiary, "bold"),
        ["ui.picker.match"] = s(c.tertiary, nil, "bold"),
        ["ui.diagnostic.error"] = s(c.error, nil, "italic"),
        ["ui.diagnostic.warning"] = s(c.yellow, nil, "italic"),
        ["ui.diagnostic.info"] = s(c.primary, nil, "italic"),
        ["diagnostic.error"] = s(c.error),
        ["diagnostic.warning"] = s(c.yellow),
        ["diagnostic.info"] = s(c.primary),
        ["diagnostic.hint"] = s(c.secondary),
        ["syntax.keyword"] = s(c.primary, nil, "bold"),
        ["syntax.keyword.conditional"] = s(c.tertiary, nil, "bold", "italic"),
        ["syntax.string"] = s(c.tertiary),
        ["syntax.string.special.key"] = s(c.tertiary),
        ["syntax.escape"] = s(c.tertiary),
        ["syntax.comment"] = s(c.outline, nil, "italic"),
        ["syntax.function"] = s(c.tertiary),
        ["syntax.function.builtin"] = s(c.tertiary),
        ["syntax.function.macro"] = s(c.tertiary),
        ["syntax.type"] = s(c.primary),
        ["syntax.type.builtin"] = s(c.primary),
        ["syntax.constructor"] = s(c.tertiary),
        ["syntax.constant"] = s(c.secondary),
        ["syntax.number"] = s(c.secondary),
        ["syntax.boolean"] = s(c.secondary),
        ["syntax.attribute"] = s(c.primary, nil, "bold"),
        ["syntax.label"] = s(c.secondary),
        ["syntax.variable"] = s(c.fg),
        ["syntax.variable.builtin"] = s(c.secondary),
        ["syntax.variable.parameter"] = s(c.muted, nil, "italic"),
        ["syntax.property"] = s(c.primary),
        ["syntax.module"] = s(c.secondary, nil, "italic"),
        ["syntax.namespace"] = s(c.secondary, nil, "italic"),
        ["syntax.operator"] = s(c.secondary, nil, "bold"),
        ["syntax.punctuation"] = s(c.outline),
        ["syntax.tag"] = s(c.secondary),
    }
end

return M
