-- Line diffs for agent-files, without the editor: hunks between two
-- texts (Myers after the common start and end, as git's signs), counts,
-- and a unified diff to read.
--
-- A hunk is {a0, an, b0, bn}: `an` lines of the old text after its first
-- `a0` became `bn` lines of the new text after its first `b0`.

local M = {}

-- The lines of `text`, without a final empty line after a last newline.
function M.lines(text)
    local list = string.split(text, "\n")
    if #list > 0 and list[#list] == "" then
        list[#list] = nil
    end
    return list
end

-- The hunks from `a` to `b` (line lists), or nil past `limit` lines
-- added or removed.
function M.hunks(a, b, limit)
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

-- Lines added and removed in `hunks`.
function M.counts(hunks)
    local added, removed = 0, 0
    for _, h in ipairs(hunks) do
        removed += h[2]
        added += h[4]
    end
    return added, removed
end

-- The new text's lines (0-based) each hunk touches, with a kind:
-- {line, kind = "added" | "changed" | "removed"} ("removed" on the line
-- above the removal, or the first).
function M.marks(hunks)
    local out = {}
    for _, h in ipairs(hunks) do
        local an, b0, bn = h[2], h[3], h[4]
        if bn == 0 then
            out[#out + 1] = { line = math.max(b0 - 1, 0), kind = "removed" }
        else
            local kind = an == 0 and "added" or "changed"
            for l = b0, b0 + bn - 1 do
                out[#out + 1] = { line = l, kind = kind }
            end
        end
    end
    return out
end

-- A unified diff of `a` to `b` (line lists) for `hunks`, with `context`
-- lines around each, as `git diff` prints its hunks.
function M.unified(a, b, hunks, context)
    local out = {}
    -- Hunks whose context touches are printed together.
    local groups = {}
    for _, h in ipairs(hunks) do
        local g = groups[#groups]
        if g and h[1] - (g.last[1] + g.last[2]) <= 2 * context then
            g.list[#g.list + 1] = h
            g.last = h
        else
            groups[#groups + 1] = { list = { h }, last = h }
        end
    end
    for _, g in ipairs(groups) do
        local first, last = g.list[1], g.last
        local a_from = math.max(first[1] - context, 0)
        local a_to = math.min(last[1] + last[2] + context, #a)
        local b_from = math.max(first[3] - context, 0)
        local b_to = math.min(last[3] + last[4] + context, #b)
        out[#out + 1] = string.format("@@ -%d,%d +%d,%d @@", a_from + 1, a_to - a_from, b_from + 1, b_to - b_from)
        local ai, bi = a_from, b_from
        for _, h in ipairs(g.list) do
            while ai < h[1] do
                out[#out + 1] = " " .. a[ai + 1]
                ai += 1
                bi += 1
            end
            for i = 1, h[2] do
                out[#out + 1] = "-" .. a[h[1] + i]
            end
            for i = 1, h[4] do
                out[#out + 1] = "+" .. b[h[3] + i]
            end
            ai = h[1] + h[2]
            bi = h[3] + h[4]
        end
        while ai < a_to do
            out[#out + 1] = " " .. a[ai + 1]
            ai += 1
        end
    end
    return out
end

return M
