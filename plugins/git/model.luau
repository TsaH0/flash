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

-- ---- Hunk actions, blame and browse (Stage 13e) ----

-- The line a hunk starts on in the new text (where its first sign is).
function M.hunk_line(h)
    if h[4] == 0 then
        return math.max(h[3] - 1, 0)
    end
    return h[3]
end

-- The hunk of `hunks` that line `line` (0-based, new text) is in, or nil.
function M.hunk_at(hunks, line)
    for _, h in ipairs(hunks) do
        local b0, bn = h[3], h[4]
        if (bn > 0 and line >= b0 and line < b0 + bn) or (bn == 0 and line == M.hunk_line(h)) then
            return h
        end
    end
    return nil
end

-- The start line of the next hunk after `line` (`dir` 1), or before it
-- (`dir` -1), wrapping around; nil without hunks.
function M.next_hunk(hunks, line, dir)
    if #hunks == 0 then
        return nil
    end
    local starts = {}
    for i, h in ipairs(hunks) do
        starts[i] = M.hunk_line(h)
    end
    table.sort(starts)
    if dir > 0 then
        for _, l in ipairs(starts) do
            if l > line then
                return l
            end
        end
        return starts[1]
    end
    for i = #starts, 1, -1 do
        if starts[i] < line then
            return starts[i]
        end
    end
    return starts[#starts]
end

-- `lines` (a text split on "\n") as its real lines: their count without
-- the empty element a final newline leaves, and whether the text ends in
-- one (an empty text counts as ending in one: it has no last line).
local function real(lines)
    local n = #lines
    if n == 0 or lines[n] == "" then
        return math.max(n - 1, 0), true
    end
    return n, false
end

-- A zero-context patch of hunk `h` of file `rel` (from the repository's
-- top), for `git apply --cached --unidiff-zero`: `old` is the index's
-- lines, `new` the buffer's (both split on "\n"). At the file's end a
-- last line without a newline is marked as git marks it, and a hunk that
-- only changes the final newline replaces the last line (review of 13e).
function M.patch(rel, old, new, h)
    local a0, an, b0, bn = h[1], h[2], h[3], h[4]
    local na, a_nl = real(old)
    local nb, b_nl = real(new)
    -- Within the real lines (a hunk may name the empty element).
    a0, b0 = math.min(a0, na), math.min(b0, nb)
    an = math.max(0, math.min(a0 + an, na) - a0)
    bn = math.max(0, math.min(b0 + bn, nb) - b0)
    if (a0 + an >= na or b0 + bn >= nb) and a_nl ~= b_nl then
        -- The final newline differs: both sides run to their last line,
        -- which is replaced with or without its newline. The lines past
        -- the hunk, and the one before it, are the same on both sides.
        an, bn = na - a0, nb - b0
        if (an == 0 and na > 0 or bn == 0 and nb > 0) and a0 > 0 and b0 > 0 then
            a0, an, b0, bn = a0 - 1, an + 1, b0 - 1, bn + 1
        end
    end
    local out = {
        "diff --git a/" .. rel .. " b/" .. rel,
        "--- a/" .. rel,
        "+++ b/" .. rel,
        -- One hunk alone: in the index's terms, the new side starts where
        -- the old one does.
        string.format("@@ -%d,%d +%d,%d @@", an > 0 and a0 + 1 or a0, an, bn > 0 and a0 + 1 or a0, bn),
    }
    local NO_NL = "\\ No newline at end of file"
    for i = a0 + 1, a0 + an do
        out[#out + 1] = "-" .. (old[i] or "")
        if i == na and not a_nl then
            out[#out + 1] = NO_NL
        end
    end
    for i = b0 + 1, b0 + bn do
        out[#out + 1] = "+" .. (new[i] or "")
        if i == nb and not b_nl then
            out[#out + 1] = NO_NL
        end
    end
    return table.concat(out, "\n") .. "\n"
end

-- The buffer's text with hunk `h` put back as the index has it: `new`'s
-- lines with `h`'s replaced by `old`'s (both split on "\n"), joined.
function M.reset_text(old, new, h)
    local a0, an, b0, bn = h[1], h[2], h[3], h[4]
    local out = {}
    for i = 1, b0 do
        out[#out + 1] = new[i]
    end
    for i = a0 + 1, a0 + an do
        out[#out + 1] = old[i]
    end
    for i = b0 + bn + 1, #new do
        out[#out + 1] = new[i]
    end
    return table.concat(out, "\n")
end

-- The lines of a buffer of `n` lines (as `string.split` counts them) a
-- reset of hunk `h` reads: from 0-based line `first` (the line above the
-- hunk) to the start of line `stop`, or to the text's end when `stop` is
-- nil (the hunk reaches the last line, whose final newline may differ).
-- A bounded window (review of 13e: the whole text of a file over 1 MiB
-- could not be read).
function M.reset_window(h, n)
    local first = math.max(h[3] - 1, 0)
    local stop = h[3] + h[4]
    if stop >= n - 1 then
        return first, nil
    end
    return first, stop
end

-- The edit `{from, to, text}` within window `w` (from line `first`, as
-- `reset_window` gives) putting hunk `h`'s old lines back: the same edit
-- as `reset_text` over the whole text, or nil if none.
function M.reset_edit(old, w, first, h)
    local window = { h[1], h[2], h[3] - first, h[4] }
    return M.edit(w, M.reset_text(old, string.split(w, "\n"), window))
end

-- The one edit `{from, to, text}` turning `a` into `b`: their common
-- bytes at both ends left alone, cut on UTF-8 character boundaries; nil
-- when they are equal.
function M.edit(a, b)
    if a == b then
        return nil
    end
    local p = 0
    local n = math.min(#a, #b)
    while p < n and string.byte(a, p + 1) == string.byte(b, p + 1) do
        p += 1
    end
    -- Back to a character's first byte.
    while p > 0 and bit32.band(string.byte(a, p + 1) or 0, 0xC0) == 0x80 do
        p -= 1
    end
    local i, j = #a, #b
    while i > p and j > p and string.byte(a, i) == string.byte(b, j) do
        i -= 1
        j -= 1
    end
    -- On past a character's continuation bytes.
    while i < #a and bit32.band(string.byte(a, i + 1), 0xC0) == 0x80 do
        i += 1
        j += 1
    end
    return { p, i, string.sub(b, p + 1, j) }
end

-- Lines added, changed and removed by `hunks` (as gitsigns counts them).
function M.counts(hunks)
    local added, changed, removed = 0, 0, 0
    for _, h in ipairs(hunks) do
        local an, bn = h[2], h[4]
        local both = math.min(an, bn)
        changed += both
        added += bn - both
        removed += an - both
    end
    return added, changed, removed
end

-- `git blame --porcelain` of one line: {author, time, summary,
-- committed}, or nil.
function M.blame(out)
    local sha = string.match(out, "^(%x+) ")
    if sha == nil then
        return nil
    end
    return {
        author = string.match(out, "\nauthor ([^\n]*)") or "?",
        time = tonumber(string.match(out, "\nauthor%-time (%d+)") or "0"),
        summary = string.match(out, "\nsummary ([^\n]*)") or "",
        committed = string.match(sha, "^0+$") == nil,
    }
end

-- `epoch` (seconds, UTC) as YYYY-MM-DD.
function M.date(epoch)
    -- Days to a civil date (Howard Hinnant's algorithm).
    local z = epoch // 86400 + 719468
    local era = (z >= 0 and z or z - 146096) // 146097
    local doe = z - era * 146097
    local yoe = (doe - doe // 1460 + doe // 36524 - doe // 146096) // 365
    local y = yoe + era * 400
    local doy = doe - (365 * yoe + yoe // 4 - yoe // 100)
    local mp = (5 * doy + 2) // 153
    local d = doy - (153 * mp + 2) // 5 + 1
    local m = mp < 10 and mp + 3 or mp - 9
    if m <= 2 then
        y += 1
    end
    return string.format("%04d-%02d-%02d", y, m, d)
end

-- The web page of `rel` at commit `sha`, line `line` (1-based), from the
-- remote URL `remote` (https, ssh or scp-like); nil for one not known.
function M.web_url(remote, sha, rel, line)
    remote = string.gsub(remote, "%s+$", "")
    local host, repo = string.match(remote, "^https?://([^/]+)/(.+)$")
    if host ~= nil then
        -- A user name (and token) before the host.
        host = string.gsub(host, "^.*@", "")
    end
    if host == nil then
        host, repo = string.match(remote, "^ssh://[^@/]+@([^/:]+)[:%d]*/(.+)$")
    end
    if host == nil then
        host, repo = string.match(remote, "^[^@/]+@([^:/]+):(.+)$")
    end
    if host == nil then
        return nil
    end
    repo = string.gsub(repo, "%.git$", "")
    repo = string.gsub(repo, "/$", "")
    local blob = string.find(host, "gitlab", 1, true) and "/-/blob/" or "/blob/"
    return "https://" .. host .. "/" .. repo .. blob .. sha .. "/" .. rel .. "#L" .. line
end

return M
