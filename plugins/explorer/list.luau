-- The explorer's directory model: pure functions over the entries
-- `ed:fs_list` returns ({name, path, kind, size, mtime, link_target?}).

local M = {}

-- The entries whose names contain `filter`, ignoring case (all without one).
function M.visible(entries, filter)
    if filter == nil or filter == "" then
        return entries
    end
    local f = string.lower(filter)
    local out = {}
    for _, e in ipairs(entries) do
        if string.find(string.lower(e.name), f, 1, true) then
            out[#out + 1] = e
        end
    end
    return out
end

-- A size for people: 812 B, 19 KB, 3.2 MB.
function M.human(size)
    if size < 1024 then
        return string.format("%d B", size)
    elseif size < 1024 * 1024 then
        return string.format("%d KB", math.floor(size / 1024 + 0.5))
    elseif size < 1024 * 1024 * 1024 then
        return string.format("%.1f MB", size / (1024 * 1024))
    end
    return string.format("%.1f GB", size / (1024 * 1024 * 1024))
end

-- One row: a mark, the name, a slash for a directory, an arrow for a link.
function M.row(e, marked)
    local mark = marked and "* " or "  "
    local name = e.name
    if e.kind == "dir" then
        name = name .. "/"
    end
    if e.link_target then
        name = name .. " -> " .. e.link_target
    end
    return mark .. name
end

-- The rows of `entries`, `marks` keyed by path.
function M.rows(entries, marks)
    local rows = {}
    for i, e in ipairs(entries) do
        rows[i] = M.row(e, marks[e.path])
    end
    return rows
end

-- The index of the entry named `name` (1 if none).
function M.find(entries, name)
    if name then
        for i, e in ipairs(entries) do
            if e.name == name or e.path == name then
                return i
            end
        end
    end
    return 1
end

-- The paths marked, in the order shown; else the one selected.
function M.targets(entries, marks, selected)
    local out = {}
    for _, e in ipairs(entries) do
        if marks[e.path] then
            out[#out + 1] = e.path
        end
    end
    if #out == 0 and selected then
        out[1] = selected.path
    end
    return out
end

return M
