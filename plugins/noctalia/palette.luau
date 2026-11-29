-- The Noctalia palette (Stage 13d D5): parsed from the generated
-- `palette.lua` (lines `key = "#rrggbb",`), and mapped onto Flash's
-- scopes as the Neovim colorscheme maps it onto highlight groups.

local M = {}

-- Every key the generator writes; a palette missing one is mid-write.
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

-- `fg` over `bg` at `alpha`, as `#rrggbb`.
function M.blend(fg: string, bg: string, alpha: number): string
    local out = "#"
    for i = 2, 6, 2 do
        local f = tonumber(string.sub(fg, i, i + 1), 16)
        local b = tonumber(string.sub(bg, i, i + 1), 16)
        out ..= string.format("%02x", math.floor(f * alpha + b * (1 - alpha) + 0.5))
    end
    return out
end

-- Flash's scopes for palette `c`.
function M.scopes(c: { [string]: string })
    local function s(fg: string?, bg: string?, ...: string)
        return { fg = fg, bg = bg, modifiers = { ... } }
    end
    return {
        ["ui.text"] = s(c.fg, c.bg),
        ["ui.selection"] = s(nil, M.blend(c.primary, c.bg, 0.25)),
        ["ui.selection.primary"] = s(nil, M.blend(c.primary, c.bg, 0.35)),
        ["ui.cursor"] = s(c.bg, c.primary),
        ["ui.search"] = s(c.on_secondary, c.secondary),
        ["ui.yank"] = s(c.on_tertiary, c.tertiary),
        ["ui.cursor-word"] = s(nil, c.surface),
        ["ui.panel.border"] = s(c.border, c.low),
        ["ui.panel.title"] = s(c.primary, c.low, "bold"),
        ["ui.panel.footer"] = s(c.outline, c.low),
        ["ui.cursor-line"] = s(nil, c.low),
        ["ui.sign.added"] = s(c.green),
        ["ui.sign.changed"] = s(c.primary),
        ["ui.sign.removed"] = s(c.error),
        ["ui.sign.error"] = s(c.error),
        ["ui.sign.warning"] = s(c.yellow),
        ["ui.virtual-text"] = s(c.outline, nil, "italic"),
        ["ui.line.highlight"] = s(nil, c.surface),
        ["ui.toast"] = s(c.fg, c.surface),
        ["ui.todo"] = s(c.on_primary, c.primary, "bold"),
        ["ui.todo.fixme"] = s(c.on_error, c.error, "bold"),
        ["ui.todo.note"] = s(c.primary, nil, "bold"),
        ["ui.compile.error"] = s(c.error, nil, "underline"),
        ["ui.compile.current"] = s(c.error, nil, "bold", "underline"),
        ["ui.statusline"] = s(c.fg, c.surface),
        ["ui.prompt"] = s(c.fg, c.bg),
        ["ui.separator"] = s(c.border),
        ["ui.popup"] = s(c.fg, c.low),
        ["ui.popup.selected"] = s(c.on_primary, c.primary, "bold"),
        ["ui.popup.border"] = s(c.border, c.low),
        ["ui.linenr"] = s(c.outline),
        ["ui.linenr.selected"] = s(c.primary, nil, "bold"),
        ["ui.virtual.jump-label"] = s(c.on_tertiary, c.tertiary, "bold"),
        ["ui.picker.match"] = s(c.tertiary, nil, "bold"),
        ["diagnostic.error"] = s(c.error, nil, "underline"),
        ["diagnostic.warning"] = s(c.yellow, nil, "underline"),
        ["diagnostic.info"] = s(c.primary, nil, "underline"),
        ["diagnostic.hint"] = s(c.secondary, nil, "underline"),
        ["syntax.keyword"] = s(c.secondary),
        ["syntax.keyword.return"] = s(c.secondary, nil, "italic"),
        ["syntax.string"] = s(c.tertiary),
        ["syntax.string.special.key"] = s(c.primary),
        ["syntax.escape"] = s(c.secondary),
        ["syntax.comment"] = s(c.outline, nil, "italic"),
        ["syntax.function"] = s(c.primary),
        ["syntax.function.builtin"] = s(c.primary, nil, "italic"),
        ["syntax.function.macro"] = s(c.tertiary),
        ["syntax.type"] = s(c.primary),
        ["syntax.type.builtin"] = s(c.primary, nil, "italic"),
        ["syntax.constructor"] = s(c.primary),
        ["syntax.constant"] = s(c.tertiary),
        ["syntax.constant.builtin"] = s(c.tertiary, nil, "bold"),
        ["syntax.number"] = s(c.tertiary),
        ["syntax.boolean"] = s(c.tertiary),
        ["syntax.attribute"] = s(c.tertiary),
        ["syntax.label"] = s(c.secondary),
        ["syntax.variable"] = s(c.fg),
        ["syntax.variable.builtin"] = s(c.error),
        ["syntax.variable.parameter"] = s(c.secondary),
        ["syntax.property"] = s(c.fg),
        ["syntax.module"] = s(c.primary),
        ["syntax.operator"] = s(c.secondary),
        ["syntax.punctuation"] = s(c.muted),
        ["syntax.punctuation.special"] = s(c.secondary),
        ["syntax.tag"] = s(c.primary),
    }
end

return M
