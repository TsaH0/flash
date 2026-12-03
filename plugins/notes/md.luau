-- Markdown for the notes plugin, without the editor: the inline pieces of
-- a line (for styling it in place), what kind of block a line is, the
-- links and tags of a note, and a rendering of a note for reading
-- (markup gone, styles and links kept by offset).
--
-- Obsidian's dialect: [[wikilinks]] with #headings and |aliases, #tags,
-- ==highlights==, - [ ] tasks, > [!callouts], and frontmatter.

local M = {}

-- Scopes by inline kind.
M.SCOPE = {
    markup = "ui.notes.markup",
    code = "ui.notes.code",
    bold = "ui.notes.bold",
    italic = "ui.notes.italic",
    strike = "ui.notes.strike",
    mark = "ui.notes.highlight",
    link = "ui.notes.link",
    tag = "ui.notes.tag",
}

local PAIRS = { ["**"] = "bold", ["__"] = "bold", ["~~"] = "strike", ["=="] = "mark" }

local function word(c)
    return c ~= "" and string.match(c, "[%w_]") ~= nil
end

-- The inline pieces of `line`, in order, covering it: {s, e, kind,
-- target?, url?, shown?} with 1-based inclusive byte ranges. `markup`
-- pieces are the syntax (`**`, `[[`, `|`, ...); a link's `shown` is what
-- reading shows.
function M.inline(line)
    local out = {}
    local n = #line
    local i = 1
    local text_from = 1
    local function add(s, e, kind, extra)
        if e >= s then
            local p = extra or {}
            p.s, p.e, p.kind = s, e, kind
            out[#out + 1] = p
        end
    end
    local function flush(upto)
        add(text_from, upto, "text")
    end
    while i <= n do
        local c = string.sub(line, i, i)
        local two = string.sub(line, i, i + 1)
        local handled = false
        if c == "`" then
            local j = string.find(line, "`", i + 1, true)
            if j then
                flush(i - 1)
                add(i, i, "markup")
                add(i + 1, j - 1, "code")
                add(j, j, "markup")
                i = j + 1
                handled = true
            end
        elseif two == "[[" then
            local j = string.find(line, "]]", i + 2, true)
            if j and j > i + 2 then
                local inner = string.sub(line, i + 2, j - 1)
                local bar = string.find(inner, "|", 1, true)
                local target = bar and string.sub(inner, 1, bar - 1) or inner
                local shown = bar and string.sub(inner, bar + 1) or inner
                flush(i - 1)
                add(i, i + 1, "markup")
                if bar then
                    add(i + 2, i + 1 + bar, "markup")
                    add(i + 2 + bar, j - 1, "link", { target = target, shown = shown })
                else
                    add(i + 2, j - 1, "link", { target = target, shown = shown })
                end
                add(j, j + 1, "markup")
                i = j + 2
                handled = true
            end
        elseif c == "[" then
            local close = string.find(line, "](", i + 1, true)
            local rp = close and string.find(line, ")", close + 2, true)
            if close and rp and close > i + 1 and not string.find(string.sub(line, i + 1, close - 1), "[", 1, true) then
                local url = string.sub(line, close + 2, rp - 1)
                flush(i - 1)
                add(i, i, "markup")
                add(i + 1, close - 1, "link", { url = url, shown = string.sub(line, i + 1, close - 1) })
                add(close, rp, "markup")
                i = rp + 1
                handled = true
            end
        elseif PAIRS[two] then
            local j = string.find(line, two, i + 2, true)
            if j and j > i + 2 then
                flush(i - 1)
                add(i, i + 1, "markup")
                add(i + 2, j - 1, PAIRS[two])
                add(j, j + 1, "markup")
                i = j + 2
                handled = true
            end
        elseif (c == "*" or c == "_") and string.sub(line, i + 1, i + 1) ~= " " then
            -- Single: an `_` only between non-word characters.
            local ok = c == "*" or not word(string.sub(line, i - 1, i - 1))
            local k = i + 1
            local found = nil
            while ok and k <= n do
                k = string.find(line, c, k, true)
                if k == nil then
                    break
                end
                if k > i + 1 and string.sub(line, k - 1, k - 1) ~= " "
                    and (c == "*" or not word(string.sub(line, k + 1, k + 1))) then
                    found = k
                    break
                end
                k += 1
            end
            if found then
                flush(i - 1)
                add(i, i, "markup")
                add(i + 1, found - 1, "italic")
                add(found, found, "markup")
                i = found + 1
                handled = true
            end
        elseif c == "#" and (i == 1 or string.match(string.sub(line, i - 1, i - 1), "%s")) then
            local tag = string.match(line, "^#([%w_/%-]+)", i)
            if tag and not string.match(tag, "^%d+$") then
                flush(i - 1)
                add(i, i + #tag, "tag", { tag = tag })
                i = i + #tag + 1
                handled = true
            end
        end
        if handled then
            text_from = i
        else
            i += 1
        end
    end
    flush(n)
    return out
end

-- What `line` is as a block, outside a fence: {kind, ...}.
-- kinds: fence (lang), heading (level, from: where its text starts),
-- hr, quote (from), task (indent, done, from), bullet (indent, from),
-- ordered (indent, n, from), table (separator?), blank, text.
function M.block(line)
    local lang = string.match(line, "^%s*```%s*([%w_+%-]*)") or string.match(line, "^%s*~~~%s*([%w_+%-]*)")
    if lang then
        return { kind = "fence", lang = lang }
    end
    local hashes, rest = string.match(line, "^(#+)%s+()")
    if hashes and #hashes <= 6 then
        return { kind = "heading", level = #hashes, from = rest }
    end
    if string.match(line, "^%s*%-%s*%-%s*%-[%s%-]*$") or string.match(line, "^%s*%*%s*%*%s*%*[%s%*]*$")
        or string.match(line, "^%s*_%s*_%s*_[%s_]*$") then
        return { kind = "hr" }
    end
    local q = string.match(line, "^%s*>%s?()")
    if q then
        return { kind = "quote", from = q, callout = string.match(line, "^%s*>%s*%[!([%w%-]+)%]") }
    end
    local indent, box, from = string.match(line, "^(%s*)[%-%*%+]%s+%[([ xX])%]%s+()")
    if indent then
        return { kind = "task", indent = #indent, done = box ~= " ", from = from }
    end
    indent, from = string.match(line, "^(%s*)[%-%*%+]%s+()")
    if indent then
        return { kind = "bullet", indent = #indent, from = from }
    end
    local num
    indent, num, from = string.match(line, "^(%s*)(%d+)[%.%)]%s+()")
    if indent then
        return { kind = "ordered", indent = #indent, n = num, from = from }
    end
    if string.match(line, "^%s*|.*|%s*$") then
        local sep = string.match(line, "^%s*|?[%s:%-|]+|?%s*$") ~= nil and string.find(line, "-", 1, true) ~= nil
        return { kind = "table", separator = sep }
    end
    if string.match(line, "^%s*$") then
        return { kind = "blank" }
    end
    return { kind = "text" }
end

-- The lines a frontmatter block takes at the start of `lines` (0 if none).
function M.frontmatter(lines)
    if lines[1] ~= "---" then
        return 0
    end
    for i = 2, math.min(#lines, 200) do
        if lines[i] == "---" or lines[i] == "..." then
            return i
        end
    end
    return 0
end

-- The wikilink targets of `text` (the note part: no #heading, no alias),
-- each once, in order; not in code.
function M.links(text)
    local out, seen = {}, {}
    local fence = false
    for line in string.gmatch(text .. "\n", "([^\n]*)\n") do
        if M.block(line).kind == "fence" then
            fence = not fence
        elseif not fence and string.find(line, "[[", 1, true) then
            for _, p in ipairs(M.inline(line)) do
                if p.kind == "link" and p.target then
                    local target = string.match(p.target, "^([^#]*)") or ""
                    target = string.gsub(string.gsub(target, "^%s+", ""), "%s+$", "")
                    if target ~= "" and not seen[string.lower(target)] then
                        seen[string.lower(target)] = true
                        out[#out + 1] = target
                    end
                end
            end
        end
    end
    return out
end

-- The #tags of `text` (outside code), each once, in order.
function M.tags(text)
    local out, seen = {}, {}
    local fence = false
    for line in string.gmatch(text .. "\n", "([^\n]*)\n") do
        local b = M.block(line)
        if b.kind == "fence" then
            fence = not fence
        elseif not fence then
            for _, p in ipairs(M.inline(line)) do
                if p.kind == "tag" and not seen[p.tag] then
                    seen[p.tag] = true
                    out[#out + 1] = p.tag
                end
            end
        end
    end
    return out
end

-- ---- Reading ----

local function width(s)
    return utf8.len(s) or #s
end

-- `line`'s inline pieces rendered: the text, and its styled ranges and
-- links relative to it (0-based start, exclusive end).
local function render_inline(line, from)
    local text = {}
    local len = 0
    local styles, links = {}, {}
    for _, p in ipairs(M.inline(string.sub(line, from or 1))) do
        local piece
        if p.kind == "markup" then
            piece = nil
        elseif p.kind == "link" then
            piece = p.shown
        else
            piece = string.sub(line, (from or 1) + p.s - 1, (from or 1) + p.e - 1)
        end
        if piece and piece ~= "" then
            if p.kind ~= "text" then
                styles[#styles + 1] = { M.SCOPE[p.kind], len, len + #piece }
            end
            if p.kind == "link" then
                links[#links + 1] = { len, len + #piece, target = p.target, url = p.url }
            end
            text[#text + 1] = piece
            len += #piece
        end
    end
    return table.concat(text), styles, links
end

-- `text` (a note) for reading: {text, styles = {{scope, start, end}},
-- links = {{start, end, target?, url?}}}, offsets 0-based in the result.
function M.render(text)
    local lines = string.split(text, "\n")
    local out = {}
    local len = 0
    local styles, links = {}, {}
    local function emit(s, base_styles, base_links, scope)
        local at = len
        out[#out + 1] = s
        len += #s + 1
        if scope then
            styles[#styles + 1] = { scope, at, at + #s }
        end
        for _, st in ipairs(base_styles or {}) do
            styles[#styles + 1] = { st[1], at + st[2], at + st[3] }
        end
        for _, l in ipairs(base_links or {}) do
            links[#links + 1] = { at + l[1], at + l[2], target = l.target, url = l.url }
        end
    end
    local i = M.frontmatter(lines) + 1
    local fence = nil
    while i <= #lines do
        local line = lines[i]
        local b = fence and (M.block(line).kind == "fence" and { kind = "fence" } or { kind = "code" }) or M.block(line)
        if b.kind == "fence" then
            if fence then
                fence = nil
            else
                fence = b.lang
                if b.lang ~= "" then
                    emit("  " .. b.lang, nil, nil, M.SCOPE.markup)
                end
            end
        elseif b.kind == "code" then
            emit("  " .. line, nil, nil, M.SCOPE.code)
        elseif b.kind == "heading" then
            local t, st, ln = render_inline(line, b.from)
            if b.level == 1 then
                emit(t, st, ln, "ui.notes.heading")
                emit(string.rep("═", math.max(width(t), 3)), nil, nil, "ui.notes.heading")
            elseif b.level == 2 then
                emit(t, st, ln, "ui.notes.heading")
                emit(string.rep("─", math.max(width(t), 3)), nil, nil, "ui.notes.heading")
            else
                local mark = b.level == 3 and "▸ " or "› "
                local shifted = {}
                for _, s in ipairs(st) do
                    shifted[#shifted + 1] = { s[1], s[2] + #mark, s[3] + #mark }
                end
                local shl = {}
                for _, l in ipairs(ln) do
                    shl[#shl + 1] = { l[1] + #mark, l[2] + #mark, target = l.target, url = l.url }
                end
                emit(mark .. t, shifted, shl, "ui.notes.heading")
            end
        elseif b.kind == "hr" then
            emit(string.rep("─", 40), nil, nil, M.SCOPE.markup)
        elseif b.kind == "quote" then
            local rest = string.sub(line, b.from)
            if b.callout then
                rest = string.gsub(rest, "^%[![%w%-]+%][%-%+]?%s*", "")
                rest = string.upper(string.sub(b.callout, 1, 1)) .. string.sub(b.callout, 2) .. (rest ~= "" and (": " .. rest) or "")
            end
            local t, st, ln = render_inline(rest, 1)
            local bar = "│ "
            local shifted, shl = {}, {}
            for _, s in ipairs(st) do
                shifted[#shifted + 1] = { s[1], s[2] + #bar, s[3] + #bar }
            end
            for _, l in ipairs(ln) do
                shl[#shl + 1] = { l[1] + #bar, l[2] + #bar, target = l.target, url = l.url }
            end
            emit(bar .. t, shifted, shl, "ui.notes.quote")
        elseif b.kind == "task" or b.kind == "bullet" or b.kind == "ordered" then
            local level = b.indent // 2
            local mark
            if b.kind == "task" then
                mark = b.done and "☑ " or "☐ "
            elseif b.kind == "ordered" then
                mark = b.n .. ". "
            else
                mark = ({ "• ", "◦ ", "▪ " })[(level % 3) + 1]
            end
            local prefix = string.rep("  ", level) .. mark
            local t, st, ln = render_inline(line, b.from)
            local shifted, shl = {}, {}
            for _, s in ipairs(st) do
                shifted[#shifted + 1] = { s[1], s[2] + #prefix, s[3] + #prefix }
            end
            for _, l in ipairs(ln) do
                shl[#shl + 1] = { l[1] + #prefix, l[2] + #prefix, target = l.target, url = l.url }
            end
            emit(prefix .. t, shifted, shl, b.kind == "task" and b.done and "ui.notes.done" or nil)
        elseif b.kind == "table" then
            -- The table's rows, aligned.
            local rows = {}
            local j = i
            while j <= #lines and M.block(lines[j]).kind == "table" do
                local raw = lines[j]
                local cells = {}
                local body = string.match(raw, "^%s*|?(.-)|?%s*$")
                for cell in string.gmatch(body .. "|", "([^|]*)|") do
                    cells[#cells + 1] = (string.gsub(string.gsub(cell, "^%s+", ""), "%s+$", ""))
                end
                rows[#rows + 1] = { cells = cells, separator = M.block(raw).separator }
                j += 1
            end
            local widths = {}
            for _, r in ipairs(rows) do
                if not r.separator then
                    for c, cell in ipairs(r.cells) do
                        local t = render_inline(cell, 1)
                        widths[c] = math.max(widths[c] or 0, width(t))
                    end
                end
            end
            for _, r in ipairs(rows) do
                if r.separator then
                    local parts = {}
                    for c = 1, #widths do
                        parts[c] = string.rep("─", widths[c] + 2)
                    end
                    emit("├" .. table.concat(parts, "┼") .. "┤", nil, nil, M.SCOPE.markup)
                else
                    local parts, st_all, ln_all = {}, {}, {}
                    local at = #"│ "
                    for c = 1, #widths do
                        local t, st, ln = render_inline(r.cells[c] or "", 1)
                        for _, s in ipairs(st) do
                            st_all[#st_all + 1] = { s[1], s[2] + at, s[3] + at }
                        end
                        for _, l in ipairs(ln) do
                            ln_all[#ln_all + 1] = { l[1] + at, l[2] + at, target = l.target, url = l.url }
                        end
                        local cell = t .. string.rep(" ", widths[c] - width(t))
                        parts[c] = cell
                        at += #cell + #" │ "
                    end
                    emit("│ " .. table.concat(parts, " │ ") .. " │", st_all, ln_all)
                end
            end
            i = j - 1
        elseif b.kind == "blank" then
            emit("")
        else
            local t, st, ln = render_inline(line, 1)
            emit(t, st, ln)
        end
        i += 1
    end
    -- No trailing empty lines.
    while #out > 0 and out[#out] == "" do
        out[#out] = nil
    end
    return { text = table.concat(out, "\n"), styles = styles, links = links }
end

return M
