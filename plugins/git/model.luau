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

-- ---- Signs (Stage 13c) ----
--
-- A hunk is {a0, an, b0, bn}: `an` lines of the old text after its first
-- `a0` lines became `bn` lines of the new text after its first `b0`.

-- `git diff -U0` of one file: its hunks, from the lines that start with
-- "@@". A header "@@ -a,b +c,d @@" (a
-- missing count is 1) starts at line a (or c) when its count is above 0,
-- and after line a (or c) when it is 0.
function M.hunks(out)
    local hunks = {}
    for a, b, c, d in string.gmatch("\n" .. out, "\n@@ %-(%d+),?(%d*) %+(%d+),?(%d*) @@") do
        local an = b == "" and 1 or tonumber(b)
        local bn = d == "" and 1 or tonumber(d)
        local a0 = tonumber(a) - (an > 0 and 1 or 0)
        local b0 = tonumber(c) - (bn > 0 and 1 or 0)
        hunks[#hunks + 1] = { a0, an, b0, bn }
    end
    return hunks
end

-- The hunks from line list `a` to line list `b` (Myers, after their
-- common start and end), or nil past `limit` lines added or removed.
function M.diff(a, b, limit)
    local n, m = #a, #b
    local pre = 0
    while pre < n and pre < m and a[pre + 1] == b[pre + 1] do
        pre += 1
    end
    local suf = 0
    while suf < n - pre and suf < m - pre and a[n - suf] == b[m - suf] do
        suf += 1
    end
    local N, Mm = n - pre - suf, m - pre - suf
    if N == 0 and Mm == 0 then
        return {}
    end
    if N == 0 or Mm == 0 then
        return { { pre, N, pre, Mm } }
    end
    -- v[k + off]: the furthest x on diagonal k = x - y. After round d,
    -- its d + 1 values (k = -d, -d + 2, ..., d) go on `trace`, flat, to
    -- walk back: about limit^2 / 2 numbers at most.
    local off = math.min(limit, N + Mm) + 2
    local v = table.create(2 * off + 1, 0)
    local trace = {}
    local function at(d, k)
        return trace[d * (d + 1) // 2 + (k + d) // 2 + 1]
    end
    local found = nil
    for d = 0, N + Mm do
        if d > limit then
            return nil
        end
        for k = -d, d, 2 do
            local x
            if k == -d or (k ~= d and v[k - 1 + off] < v[k + 1 + off]) then
                x = v[k + 1 + off]
            else
                x = v[k - 1 + off] + 1
            end
            local y = x - k
            while x < N and y < Mm and a[pre + x + 1] == b[pre + y + 1] do
                x += 1
                y += 1
            end
            v[k + off] = x
            trace[#trace + 1] = x
            if x >= N and y >= Mm then
                found = d
                break
            end
        end
        if found then
            break
        end
    end
    -- Back from the end: each round is one line removed or added after
    -- a run of equal lines; consecutive ones make a hunk.
    local edits = {}
    local x, y = N, Mm
    for d = found, 1, -1 do
        local k = x - y
        local pk
        if k == -d or (k ~= d and at(d - 1, k - 1) < at(d - 1, k + 1)) then
            pk = k + 1
        else
            pk = k - 1
        end
        local px = at(d - 1, pk)
        local py = px - pk
        -- From diagonal k + 1 is down: a line added.
        edits[#edits + 1] = { px, py, pk == k + 1 }
        x, y = px, py
    end
    local hunks = {}
    local h = nil
    for i = #edits, 1, -1 do
        local px, py, added = edits[i][1], edits[i][2], edits[i][3]
        if h == nil or h[1] + h[2] ~= px or h[3] + h[4] ~= py then
            h = { px, 0, py, 0 }
            hunks[#hunks + 1] = h
        end
        if added then
            h[4] += 1
        else
            h[2] += 1
        end
    end
    for _, hk in ipairs(hunks) do
        hk[1] += pre
        hk[3] += pre
    end
    return hunks
end

-- The signs of `hunks` in the new text, {line (0-based), sign, scope}:
-- "+" on added lines, "~" on changed ones, "_" on the line above removed
-- ones (or the first line).
function M.signs(hunks)
    local signs = {}
    for _, h in ipairs(hunks) do
        local an, b0, bn = h[2], h[3], h[4]
        if bn == 0 then
            signs[#signs + 1] = { line = math.max(b0 - 1, 0), sign = "_", scope = "ui.sign.removed" }
        else
            local sign, scope = "~", "ui.sign.changed"
            if an == 0 then
                sign, scope = "+", "ui.sign.added"
            end
            for l = b0, b0 + bn - 1 do
                signs[#signs + 1] = { line = l, sign = sign, scope = scope }
            end
        end
    end
    return signs
end

return M
