-- Git's output, parsed: pure functions, no editor calls.

local M = {}

-- Splits `s` on NUL bytes (porcelain -z output).
local function split_nul(s)
    local out = {}
    for part in string.gmatch(s, "([^%z]*)%z") do
        out[#out + 1] = part
    end
    return out
end

-- `git status --porcelain=v1 -b -z`: the branch line and the files, in
-- three sections. Each file is {path, code, section}; a file staged and
-- changed again is in both Staged and Unstaged.
function M.status(out)
    local parts = split_nul(out)
    local branch, staged, unstaged, untracked = "", {}, {}, {}
    local i = 1
    while i <= #parts do
        local p = parts[i]
        if string.sub(p, 1, 3) == "## " then
            branch = string.sub(p, 4)
        elseif #p >= 4 then
            local x, y, path = string.sub(p, 1, 1), string.sub(p, 2, 2), string.sub(p, 4)
            if x == "R" or x == "C" then
                -- A rename's old name follows as its own part.
                i = i + 1
            end
            if x == "?" and y == "?" then
                untracked[#untracked + 1] = { path = path, code = "??", section = "untracked" }
            else
                if x ~= " " and x ~= "!" then
                    staged[#staged + 1] = { path = path, code = x, section = "staged" }
                end
                if y ~= " " and y ~= "!" then
                    unstaged[#unstaged + 1] = { path = path, code = y, section = "unstaged" }
                end
            end
        end
        i = i + 1
    end
    return { branch = branch, staged = staged, unstaged = unstaged, untracked = untracked }
end

-- The status as rows: a header per non-empty section, then its files.
-- Each row is {text, file?}.
function M.status_rows(s)
    local rows = {}
    local function section(title, files)
        if #files == 0 then
            return
        end
        rows[#rows + 1] = { text = title .. " (" .. #files .. ")" }
        for _, f in ipairs(files) do
            rows[#rows + 1] = { text = "  " .. f.code .. " " .. f.path, file = f }
        end
    end
    section("Staged", s.staged)
    section("Unstaged", s.unstaged)
    section("Untracked", s.untracked)
    if #rows == 0 then
        rows[1] = { text = "  (nothing to commit, working tree clean)" }
    end
    return rows
end

-- `git branch --format=%(HEAD)%(refname:short)`: {name, current}.
function M.branches(out)
    local list = {}
    for line in string.gmatch(out, "[^\n]+") do
        local head, name = string.sub(line, 1, 1), string.sub(line, 2)
        list[#list + 1] = { name = name, current = head == "*" }
    end
    return list
end

-- `git log --format=%h%x09%s -n N`: {hash, subject}.
function M.log(out)
    local list = {}
    for line in string.gmatch(out, "[^\n]+") do
        local hash, subject = string.match(line, "^(%S+)\t(.*)$")
        if hash then
            list[#list + 1] = { hash = hash, subject = subject }
        end
    end
    return list
end

-- A commit message from the buffer's text: comment lines (starting with
-- `#`) dropped, blank lines at either end trimmed. Empty means abandon.
function M.message(text)
    local lines = {}
    for line in string.gmatch(text .. "\n", "([^\n]*)\n") do
        if string.sub(line, 1, 1) ~= "#" then
            lines[#lines + 1] = line
        end
    end
    while #lines > 0 and string.match(lines[1], "^%s*$") do
        table.remove(lines, 1)
    end
    while #lines > 0 and string.match(lines[#lines], "^%s*$") do
        table.remove(lines)
    end
    return table.concat(lines, "\n")
end

-- `git diff -U0` of one file: its signs, {line (0-based), sign, scope}.
-- A hunk "@@ -a,b +c,d @@" adds d lines at c when b is 0, removes b lines
-- after c when d is 0 (a sign on line c, or the first line), and
-- changes d lines otherwise.
function M.hunks(out)
    local signs = {}
    for b, c, d in string.gmatch(out, "\n?@@ %-%d+,?(%d*) %+(%d+),?(%d*) @@") do
        local old = b == "" and 1 or tonumber(b)
        local start = tonumber(c)
        local new = d == "" and 1 or tonumber(d)
        if new == 0 then
            signs[#signs + 1] = { line = math.max(start - 1, 0), sign = "_", scope = "ui.sign.removed" }
        else
            local sign, scope = "~", "ui.sign.changed"
            if old == 0 then
                sign, scope = "+", "ui.sign.added"
            end
            for l = start, start + new - 1 do
                signs[#signs + 1] = { line = l - 1, sign = sign, scope = scope }
            end
        end
    end
    return signs
end

return M
