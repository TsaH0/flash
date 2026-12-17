-- Multibuffer: pieces of many files (excerpts: a search's matches, or the
-- diagnostics, with the lines around them) in one buffer to edit, each
-- file's in a block under its name, coloured and numbered as in the file.
-- `C-s` puts the edits into the files' own buffers, where they are undone
-- and saved as any other; `ret` goes to a line in its file; `] m` and
-- `[ m` move by excerpt.

local ed = ...

-- Lines shown above and below each match.
local CONTEXT = 2
local MAX_MATCHES = 200
-- Lines read at a time from a buffer.
local BATCH = 2000
-- The most bytes `ed:decorate` takes as a line's text.
local MAX_MESSAGE = 256

-- The worst first; signs as the editor's own for diagnostics.
local SEVERITY = {
    error = { rank = 1, sign = "●", prefix = "■ ", scope = "ui.sign.error" },
    warning = { rank = 2, sign = "▲", prefix = "▲ ", scope = "ui.sign.warning" },
    info = { rank = 3, sign = "ℹ", prefix = "● ", scope = "ui.virtual-text" },
    hint = { rank = 4, sign = "◆", prefix = "◆ ", scope = "ui.virtual-text" },
}

local S = {
    buf = nil,
    -- Makes the excerpts again.
    again = nil,
    -- In the order shown: {path, first, lines, marks}, `lines` being the
    -- file's as last read or synced, from its line `first` (0-based).
    -- Where they are now is the editor's to say (`ed:excerpts`).
    excerpts = {},
    -- The wait before the list follows new diagnostics.
    timer = nil,
}

-- `p` from the start directory.
local function rel(p)
    local start = path.start() .. "/"
    if string.sub(p, 1, #start) == start then
        return string.sub(p, #start + 1)
    end
    return p
end

local function split(text)
    return string.split(text, "\n")
end

-- The lines `first` to `last` of `v`'s document.
local function read_lines(ed, v, first, last)
    local out = {}
    while first <= last do
        local to = math.min(first + BATCH - 1, last)
        local spans = ed:line_spans(v, { first, to })
        local lines = split(ed:text(v, spans[1], spans[4]))
        for i = 1, to - first + 1 do
            out[#out + 1] = lines[i]
        end
        first = to + 1
    end
    return out
end

-- The document's lines, without the empty one after a final newline.
local function all_lines(ed, v)
    local lines = read_lines(ed, v, 0, ed:line_count(v) - 1)
    if #lines > 1 and lines[#lines] == "" then
        lines[#lines] = nil
    end
    return lines
end

-- One view of each open file, by path.
local function open_files(ed)
    local out = {}
    for _, v in ipairs(ed:views()) do
        local p = ed:path(v)
        if p ~= nil and out[p] == nil then
            out[p] = v
        end
    end
    return out
end

local function sorted_keys(t)
    local out = {}
    for k in pairs(t) do
        out[#out + 1] = k
    end
    table.sort(out)
    return out
end

-- The line the cursor of `v` is on.
local function cursor_line(ed, v)
    return ed:lines(v, { ed:ranges(v)[2] })[1]
end

local function go(ed, v, line, col)
    line = math.min(line, ed:line_count(v) - 1)
    local spans = ed:line_spans(v, { line })
    local at = math.min(spans[1] + (col or 0), spans[2])
    ed:set_ranges(v, { at, at })
end

-- Adds the excerpts of a file's `matches` ({line, severity?, text?}, by line) to
-- `out`: one for matches whose context touches, so that no line is shown,
-- and edited, twice. `count` says how many there are, beside its name.
local function add_excerpts(out, p, lines, matches, count)
    local last
    for _, m in ipairs(matches) do
        if m.line < #lines then
            local first = math.max(0, m.line - CONTEXT)
            local to = math.min(#lines - 1, m.line + CONTEXT)
            if last == nil or first > last.first + #last.lines then
                last = { path = p, first = first, lines = {}, marks = {}, count = count }
                out[#out + 1] = last
            end
            for i = last.first + #last.lines, to do
                last.lines[#last.lines + 1] = lines[i + 1]
            end
            last.marks[#last.marks + 1] = { line = m.line - last.first, severity = m.severity, text = m.text }
        end
    end
end

-- The line between two excerpts of one file.
local GAP = "⋯"

-- A file's name and its directory, from the start directory.
local function parts(p)
    local short = rel(p)
    local dir, name = string.match(short, "^(.*)/([^/]+)$")
    return name or short, dir or ""
end

-- Makes `excerpts` the ones shown: the multibuffer's text, and what dresses
-- it, by line: {blocks, places, gaps, decor, names, dim}.
local function compose(title, excerpts)
    local out = {
        title,
        "ret go to   ] m [ m move   C-s sync",
    }
    local look = { blocks = {}, places = {}, gaps = {}, decor = {}, names = {}, dim = { { line = 1 } } }
    for i, x in ipairs(excerpts) do
        local before = excerpts[i - 1]
        if before ~= nil and before.path == x.path then
            look.gaps[#look.gaps + 1] = { #out, #out }
            look.dim[#look.dim + 1] = { line = #out }
            out[#out + 1] = GAP
        else
            local name, dir = parts(x.path)
            look.gaps[#look.gaps + 1] = { i == 1 and 0 or #out, #out + 1 }
            out[#out + 1] = ""
            look.blocks[#look.blocks + 1] = { first = #out }
            look.names[#look.names + 1] = { line = #out, len = #name }
            look.dim[#look.dim + 1] = { line = #out, from = #name }
            look.decor[#look.decor + 1] = { line = #out, text = "· " .. x.count, text_scope = "ui.virtual-text" }
            out[#out + 1] = name .. (dir ~= "" and "  " .. dir or "")
        end
        for _, m in ipairs(x.marks) do
            local scope = m.severity and m.severity.scope
            look.decor[#look.decor + 1] = {
                line = #out + m.line,
                sign = m.severity and m.severity.sign or "•",
                sign_scope = scope,
                text = m.text,
                text_scope = scope,
            }
        end
        look.places[i] = { line = #out, count = #x.lines, source_line = x.first }
        table.move(x.lines, 1, #x.lines, #out + 1, out)
        look.blocks[#look.blocks].last = #out - 1
    end
    if #excerpts == 0 then
        look.gaps[1] = { 0, #out - 1 }
    end
    S.excerpts = excerpts
    return table.concat(out, "\n") .. "\n", look
end

-- Where the excerpts are now, in the multibuffer and in their files.
local function places(ed)
    return ed:excerpts(S.buf)
end

-- Dresses the multibuffer's view `v`, whose text is `compose`'s: the
-- blocks, the excerpts' colours and numbers, the signs and messages. The
-- lines between excerpts are read-only.
local function dress(ed, v, look)
    ed:unmark(v)
    local files = open_files(ed)
    for i, place in ipairs(look.places) do
        place.source = files[S.excerpts[i].path]
    end
    ed:set_excerpts(S.buf, look.places)
    -- The bytes of lines `first` to `last`, the last line break included.
    local function bytes(first, last)
        local spans = ed:line_spans(v, { first, last })
        return spans[1], spans[4]
    end
    local function pairs_of(list, first, last)
        local out = {}
        for _, x in ipairs(list) do
            out[#out + 1], out[#out + 2] = bytes(x[first], x[last])
        end
        return out
    end
    ed:mark(v, pairs_of(look.blocks, "first", "last"), "ui.block.header", { block = true })
    -- Over all the parts styled below: no style of its own.
    ed:mark(v, pairs_of(look.gaps, 1, 2), "ui.block", { read_only = true })
    local dim, names = {}, {}
    for _, d in ipairs(look.dim) do
        local from, to = bytes(d.line, d.line)
        dim[#dim + 1], dim[#dim + 2] = from + (d.from or 0), to
    end
    ed:mark(v, dim, "ui.virtual-text")
    for _, n in ipairs(look.names) do
        local at = bytes(n.line, n.line)
        names[#names + 1], names[#names + 2] = at, at + n.len
    end
    local from, to = bytes(0, 0)
    names[#names + 1], names[#names + 2] = from, to
    ed:mark(v, names, "ui.block.title")
    ed:decorate(v, look.decor)
end

local function render(ed, title, excerpts)
    local text, look = compose(title, excerpts)
    if S.buf == nil or not pcall(ed.set_text, ed, S.buf, text) then
        S.buf = ed:buffer({ name = "multibuffer", text = text, listed = true })
        ed:bind_local(S.buf, "normal", {
            ret = "multibuffer-goto",
            ["] m"] = "multibuffer-next",
            ["[ m"] = "multibuffer-prev",
            ["C-s"] = "multibuffer-sync",
        })
    end
    local v = ed:show(S.buf)
    dress(ed, v, look)
    go(ed, v, #excerpts > 0 and look.places[1].line or 0)
end

-- What a line's diagnostics say: the first line of the worst one's
-- message, cut to what a decoration takes, and how many more there are.
local function message_of(d, count)
    local more = count > 1 and " (+" .. (count - 1) .. ")" or ""
    local text = SEVERITY[d.severity].prefix .. string.match(d.message, "[^\r\n]*")
    local room = MAX_MESSAGE - #more
    if #text > room then
        local cut = room - #"…"
        -- Not inside a character.
        while bit32.band(string.byte(text, cut + 1), 0xC0) == 0x80 do
            cut -= 1
        end
        text = string.sub(text, 1, cut) .. "…"
    end
    return text .. more
end

-- `{error = 1, warning = 2}` as "1 error, 2 warnings".
local function tally(counts)
    local out = {}
    for _, name in ipairs({ "error", "warning", "info", "hint" }) do
        local n = counts[name]
        if n ~= nil then
            out[#out + 1] = n .. " " .. name .. ((n == 1 or name == "info") and "" or "s")
        end
    end
    return table.concat(out, ", ")
end

-- The title and excerpts of the open files' diagnostics: one match a line.
local function diagnosed(ed)
    local out = {}
    local all = {}
    local files = open_files(ed)
    for _, p in ipairs(sorted_keys(files)) do
        local matches = {}
        local counts = {}
        local worst, count
        for _, d in ipairs(ed:diagnostics(files[p])) do
            if worst == nil or d.line ~= worst.line then
                worst, count = d, 0
                matches[#matches + 1] = { line = d.line }
            elseif SEVERITY[d.severity].rank < SEVERITY[worst.severity].rank then
                worst = d
            end
            count += 1
            counts[d.severity] = (counts[d.severity] or 0) + 1
            all[d.severity] = (all[d.severity] or 0) + 1
            local m = matches[#matches]
            m.severity, m.text = SEVERITY[worst.severity], message_of(worst, count)
        end
        if #matches > 0 then
            add_excerpts(out, p, all_lines(ed, files[p]), matches, tally(counts))
        end
    end
    return #out > 0 and "Diagnostics: " .. tally(all) or "No diagnostics in the open files", out
end

local function diagnostics(ed)
    S.again = diagnostics
    render(ed, diagnosed(ed))
end

-- The multibuffer's view, if it has one.
local function own_view(ed)
    for _, v in ipairs(S.buf ~= nil and ed:views() or {}) do
        if ed:buffer_of(v) == S.buf then
            return v
        end
    end
    return nil
end

-- Whether `lines`, the multibuffer's, hold edits not synced, its excerpts
-- being `at`.
local function edited(lines, at)
    for i, x in ipairs(S.excerpts) do
        local place = at[i]
        if
            place.count ~= #x.lines
            or table.concat(lines, "\n", place.line + 1, place.line + place.count) ~= table.concat(x.lines, "\n")
        then
            return true
        end
    end
    return false
end

-- Lists the diagnostics as they are now, where the multibuffer is shown,
-- its cursor on the line of the file it was on. Edits not synced stay: the
-- list is then left as it is.
local function follow(ed)
    local v = own_view(ed)
    if v == nil or S.again ~= diagnostics then
        return
    end
    local lines = all_lines(ed, v)
    local at = places(ed)
    if edited(lines, at) then
        return
    end
    local row = cursor_line(ed, v)
    local col = ed:ranges(v)[2] - ed:line_spans(v, { row })[1]
    local p, line
    for i, place in ipairs(at) do
        if row >= place.line and row < place.line + place.count then
            p, line = S.excerpts[i].path, place.source_line + row - place.line
        end
    end
    local text, look = compose(diagnosed(ed))
    if text ~= table.concat(lines, "\n") .. "\n" then
        ed:set_text(S.buf, text)
        for i, place in ipairs(look.places) do
            local offset = p == S.excerpts[i].path and line - place.source_line or -1
            if offset >= 0 and offset < place.count then
                row = place.line + offset
            end
        end
        go(ed, v, row, col)
    end
    dress(ed, v, look)
end

-- 200 ms after the last change, as a server sends many at once.
ed:on("diagnostics", function(ed)
    if S.again ~= diagnostics then
        return
    end
    if S.timer ~= nil then
        S.timer:cancel()
    end
    S.timer = ed:after(200, function(ed)
        S.timer = nil
        follow(ed)
    end)
end)

-- The lines of each file that have `query`, by path, from `rg`; nil and
-- why if it cannot run.
local function rg(ed, query)
    local done, why = ed:run({
        cmd = { "rg", "--null", "--line-number", "--no-heading", "--color=never", "-F", "-e", query, "." },
        cwd = path.start(),
        max_output = 2 * 1024 * 1024,
    })
    if done == nil then
        return nil, why
    end
    -- 1: nothing found.
    if done.code ~= 0 and done.code ~= 1 then
        return nil, "rg: " .. done.stderr
    end
    local found, count = {}, 0
    for row in string.gmatch(done.stdout, "[^\n]+") do
        local file, line = string.match(row, "^%./(%Z+)%z(%d+):")
        if file ~= nil and count < MAX_MATCHES then
            local p = path.join(path.start(), file)
            found[p] = found[p] or {}
            table.insert(found[p], { line = tonumber(line) - 1 })
            count += 1
        end
    end
    return found
end

-- Open buffers are searched as they stand, unsaved edits too; the other
-- files by `rg`, if granted.
local function search(ed, query)
    local function again(ed)
        search(ed, query)
    end
    S.again = again
    ed:task(function(ed)
        local found = {}
        if ed:granted("run:rg") then
            local why
            found, why = rg(ed, query)
            if found == nil then
                ed:notify("multibuffer: " .. why)
                return
            end
        end
        local files = open_files(ed)
        for p, v in pairs(files) do
            found[p] = {}
        end
        local out, left = {}, MAX_MATCHES
        for _, p in ipairs(sorted_keys(found)) do
            local matches, lines = found[p], nil
            if files[p] ~= nil then
                lines = all_lines(ed, files[p])
                for i, line in ipairs(lines) do
                    if #matches < left and string.find(line, query, 1, true) then
                        matches[#matches + 1] = { line = i - 1 }
                    end
                end
            else
                local text = ed:fs_read(p)
                lines = text ~= nil and split(text) or {}
                if #lines > 1 and lines[#lines] == "" then
                    lines[#lines] = nil
                end
            end
            if left > 0 then
                local n = #matches
                add_excerpts(out, p, lines, matches, n .. (n == 1 and " match" or " matches"))
            end
            left = math.max(0, left - #matches)
        end
        -- Another list was asked for while this one was read.
        if S.again == again then
            render(ed, "Search: " .. query .. (left == 0 and "  (the first " .. MAX_MATCHES .. ")" or ""), out)
        end
    end)
end

ed:command("multibuffer-diagnostics", "Show the open buffers' diagnostics, with their context, in one buffer to edit", function(ed)
    diagnostics(ed)
end)

ed:command("multibuffer-search", "Show every match of a text, with its context, in one buffer to edit", function(ed, arg)
    if arg ~= nil and arg ~= "" then
        search(ed, arg)
        return
    end
    ed:task(function(ed)
        local query = ed:input({ prompt = "multibuffer search: " })
        if query ~= nil and query ~= "" then
            search(ed, query)
        end
    end)
end)

ed:command("multibuffer-refresh", "Make the multibuffer again, dropping edits not synced", function(ed)
    if S.again == nil then
        ed:notify("multibuffer: nothing to refresh")
        return
    end
    S.again(ed)
end)

-- The focused view, its lines and where the excerpts are in them, if it
-- shows the multibuffer.
local function current(ed)
    local v = ed:focus()
    if v == nil or S.buf == nil or ed:buffer_of(v) ~= S.buf then
        ed:notify("multibuffer: not in the multibuffer")
        return nil
    end
    return v, all_lines(ed, v), places(ed)
end

-- Goes to the next excerpt, or the previous one, round the ends.
local function to_excerpt(ed, forward)
    local v, _, at = current(ed)
    if v == nil or #at == 0 then
        return
    end
    local line = cursor_line(ed, v)
    local target = (forward and at[1] or at[#at]).line
    for i = 1, #at do
        local place = at[forward and i or #at + 1 - i]
        local inside = line >= place.line and line < place.line + place.count
        if not inside and (place.line > line) == forward then
            target = place.line
            break
        end
    end
    go(ed, v, target)
end

ed:command("multibuffer-next", "Go to the multibuffer's next excerpt (bound in it)", function(ed)
    to_excerpt(ed, true)
end)

ed:command("multibuffer-prev", "Go to the multibuffer's previous excerpt (bound in it)", function(ed)
    to_excerpt(ed, false)
end)

ed:command("multibuffer-goto", "Go to the line under the cursor in its own file (bound in the multibuffer)", function(ed)
    local v, _, at = current(ed)
    if v == nil then
        return
    end
    local row = cursor_line(ed, v)
    for i, x in ipairs(S.excerpts) do
        local place = at[i]
        -- The lines above an excerpt (its header) go to its first line.
        if row < place.line + place.count then
            local line = place.source_line + math.max(0, row - place.line)
            local source = open_files(ed)[x.path]
            if source ~= nil then
                ed:set_focus(source)
                go(ed, source, line)
                return
            end
            ed:task(function(ed)
                local ok, why = ed:open(x.path)
                local opened = open_files(ed)[x.path]
                if not ok or opened == nil then
                    ed:notify("multibuffer: " .. tostring(why or "could not open " .. rel(x.path)))
                    return
                end
                go(ed, opened, line)
            end)
            return
        end
    end
end)

-- Puts `new` in place of excerpt `x`'s lines in `v`, from line `first` on:
-- false if the file's are no longer the ones the excerpt was made from.
-- Either may be empty: whole lines go out or in.
local function write_back(ed, v, first, x, new)
    local last = first + #x.lines - 1
    if math.max(first, last) >= ed:line_count(v) then
        return false
    end
    local from = ed:line_spans(v, { first })[1]
    local to = #x.lines > 0 and ed:line_spans(v, { last })[2] or from
    local text = ed:text(v, from, to)
    local old = table.concat(x.lines, "\n")
    local put = table.concat(new, "\n")
    if #x.lines == 0 then
        put ..= "\n"
    elseif string.sub(text, -1) == "\n" then
        old ..= "\n"
        put ..= #new > 0 and "\n" or ""
    end
    if text ~= old then
        return false
    end
    local ok, revision = pcall(ed.propose, ed, v, ed:revision(v), { from, to, put })
    return ok and revision ~= nil
end

ed:command("multibuffer-sync", "Put the multibuffer's edits into the buffers they came from (bound in it)", function(ed)
    local v, lines, at = current(ed)
    if v == nil then
        return
    end
    local files = open_files(ed)
    local synced, changed, closed = 0, 0, 0
    for i, x in ipairs(S.excerpts) do
        local new = table.move(lines, at[i].line + 1, at[i].line + at[i].count, 1, {})
        if table.concat(new, "\n") ~= table.concat(x.lines, "\n") or #new ~= #x.lines then
            if files[x.path] == nil then
                closed += 1
            -- Asked again: an earlier excerpt's sync moved this one's lines.
            elseif write_back(ed, files[x.path], places(ed)[i].source_line, x, new) then
                synced += 1
                x.lines = new
            else
                changed += 1
            end
        end
    end
    local message = "multibuffer: " .. synced .. " synced"
    if changed > 0 then
        message ..= ", " .. changed .. " changed since in their file (multibuffer-refresh)"
    end
    if closed > 0 then
        message ..= ", " .. closed .. " not open (ret on one opens it)"
    end
    ed:notify(message)
end)
