-- The status line (Stage 13e D6): segments after the position, as the
-- owner's lualine has them: `main +3 ~1 -2` (git's service: what its
-- signs keep), `E2 W1` (the buffer's diagnostics), `rust` (its language).
-- They are made again only when the view, its revision or mode, git's
-- counts or the diagnostics change.
-- The mode, the file name and the position are the status line's own.

local ed = ...

-- Git loaded at startup, for its branch and signs (if it is on).
pcall(ed.run, ed, "git-start")

ed:segment("git", function(ed, v)
    local git = ed:service("git")
    if git == nil then
        return nil
    end
    local ok, c = pcall(git.counts, ed, v)
    if not ok or c == nil or c.branch == nil then
        return nil
    end
    local parts = { c.branch }
    if c.added > 0 then
        parts[#parts + 1] = "+" .. c.added
    end
    if c.changed > 0 then
        parts[#parts + 1] = "~" .. c.changed
    end
    if c.removed > 0 then
        parts[#parts + 1] = "-" .. c.removed
    end
    return table.concat(parts, " ")
end)

local LETTERS = { { "error", "E" }, { "warning", "W" }, { "info", "I" }, { "hint", "H" } }

ed:segment("diagnostics", function(ed, v)
    local n = {}
    for _, d in ipairs(ed:diagnostics(v)) do
        n[d.severity] = (n[d.severity] or 0) + 1
    end
    local parts = {}
    for _, l in ipairs(LETTERS) do
        if n[l[1]] then
            parts[#parts + 1] = l[2] .. n[l[1]]
        end
    end
    if #parts == 0 then
        return nil
    end
    return table.concat(parts, " ")
end)

ed:segment("language", function(ed, v)
    return ed:language(v)
end)

-- What the segments show also changes without an edit: git's counts and
-- branch, and a buffer's diagnostics. Both come as events; nothing is
-- looked at while the editor is idle.
ed:on("plugin", { name = "git:changed" }, function(ed)
    ed:segments_stale()
end)
ed:on("diagnostics", function(ed)
    ed:segments_stale()
end)
