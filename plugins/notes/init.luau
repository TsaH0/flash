-- notes (Stage 14): Obsidian-style markdown notes on `space n`, as
-- Emacs's org-roam and markdown-mode.
--
-- In a note (a `.md` file), the lines on screen are styled: headings,
-- **bold**, *italic*, ~~struck~~, ==highlighted==, `code`, [[wikilinks]]
-- (a missing note's in another color), #tags, quotes, done tasks, code
-- blocks, with the markup dimmed. `g f` on a link opens its note (made if
-- missing). `space n` then:
--   f  find a note          n  new note          d  today's daily note
--   b  backlinks            t  notes by tag      l  insert a link
--   x  toggle a task        p  reading view (rendered, follows edits)
--
-- The vault is the `notes-dir` option (default: where Flash started).
-- Grants: fs.read and fs.write of the vault (and open: for its notes),
-- e.g. `[plugins.notes] allow = ["fs.read:.", "fs.write:.", "open:."]`.

local ed = ...
local md = require("./md")

ed:option({
    name = "notes-dir",
    doc = "The notes vault: a directory (~ for home; empty: where Flash started).",
    kind = "string",
    default = "",
    max_len = 1024,
})
ed:option({
    name = "notes-daily-dir",
    doc = "The daily notes' directory, in the vault.",
    kind = "string",
    default = "daily",
    max_len = 256,
})
ed:option({
    name = "notes-style",
    doc = "Style markdown in notes (headings, links, tags, emphasis).",
    kind = "bool",
    default = true,
})

local MAX_NOTES = 20000
local MAX_DEPTH = 12

local S = {
    -- lower-case stem -> path, and every note's path.
    names = {},
    notes = {},
    indexed = false,
    -- view -> {first, last}, for styling.
    shown = {},
    -- note path -> {rev, list}: its fence lines' offsets at revision rev.
    fences = {},
    -- views to style at the next turn of the loop (out of the hook).
    pending = {},
    preview = nil,
    pbuf = ed:buffer({ name = "notes://reading", text = "", read_only = true }),
}

-- ---- The vault ----

local function vault(ed)
    local d = ed:get("notes-dir")
    if d == "" then
        return path.start()
    end
    if d == "~" then
        return path.home()
    end
    if string.sub(d, 1, 2) == "~/" then
        return path.join(path.home(), string.sub(d, 3))
    end
    if string.sub(d, 1, 1) ~= "/" then
        return path.join(path.start(), d)
    end
    return d
end

local function is_note(p)
    return type(p) == "string" and string.lower(string.sub(p, -3)) == ".md"
end

local function stem(p)
    local name = path.name(p) or p
    return string.sub(name, 1, -4)
end

local function relative(ed, p)
    local v = vault(ed)
    if string.sub(p, 1, #v + 1) == v .. "/" then
        return string.sub(p, #v + 2)
    end
    return p
end

local function add_note(p)
    local key = string.lower(stem(p))
    if S.names[key] == nil then
        S.names[key] = p
        S.notes[#S.notes + 1] = p
    end
end

-- Walks the vault for notes (hidden directories skipped). In a task. Two
-- walks at once (the load's and a command's) each finish: the index is
-- replaced whole at the end, never seen half built.
local function index(ed)
    local names, notes = {}, {}
    local function walk(dir, depth)
        if depth > MAX_DEPTH or #notes >= MAX_NOTES then
            return
        end
        local entries = ed:fs_list(dir)
        if type(entries) ~= "table" then
            return
        end
        for _, e in ipairs(entries) do
            local name = e.name or ""
            if string.sub(name, 1, 1) ~= "." then
                if e.kind == "dir" then
                    walk(e.path, depth + 1)
                elseif is_note(e.path) then
                    local key = string.lower(stem(e.path))
                    if names[key] == nil then
                        names[key] = e.path
                        notes[#notes + 1] = e.path
                    end
                end
            end
        end
    end
    walk(vault(ed), 0)
    table.sort(notes)
    -- Notes made meanwhile (a save) are kept.
    for _, p in ipairs(S.notes) do
        local key = string.lower(stem(p))
        if names[key] == nil then
            names[key] = p
            notes[#notes + 1] = p
        end
    end
    S.names, S.notes = names, notes
    S.indexed = true
end

local function ensure_index(ed)
    if not S.indexed then
        index(ed)
    end
end

-- The note `target` ([[target]] or a relative .md path) names: its path,
-- and whether it exists.
local function resolve(ed, target)
    target = string.match(target, "^([^#|]*)") or target
    target = string.gsub(string.gsub(target, "^%s+", ""), "%s+$", "")
    if target == "" then
        return nil
    end
    if is_note(target) then
        target = string.sub(target, 1, -4)
    end
    if string.find(target, "/", 1, true) then
        local p = path.join(vault(ed), target .. ".md")
        return p, S.names[string.lower(stem(p))] == p
    end
    local p = S.names[string.lower(target)]
    if p then
        return p, true
    end
    return path.join(vault(ed), target .. ".md"), false
end

-- Every note's text, read now: {{path, text}}. In a task.
local function read_all(ed)
    ensure_index(ed)
    local out = {}
    for _, p in ipairs(S.notes) do
        local text = ed:fs_read(p)
        if type(text) == "string" then
            out[#out + 1] = { path = p, text = text }
        end
    end
    return out
end

-- Opens `p` (made with `seed` if missing) and puts the cursor on `line`.
-- In a task.
local function open_note(ed, p, seed, line)
    if seed then
        local st = ed:fs_stat(p)
        if st == nil then
            local dir = path.parent(p)
            if dir and ed:fs_stat(dir) == nil then
                ed:fs_mkdir(dir)
            end
            local ok, why = ed:fs_write(p, seed)
            if not ok then
                ed:notify("notes: " .. tostring(why))
                return
            end
            add_note(p)
        end
    end
    local ok, why = ed:open(p)
    if not ok then
        ed:notify("notes: " .. tostring(why))
        return
    end
    if line then
        local v = ed:focus()
        if v then
            local spans = ed:line_spans(v, { math.min(line, ed:line_count(v) - 1) })
            ed:set_ranges(v, { spans[1], spans[1] })
        end
    end
end

-- ---- Styling the lines on screen ----

local function view_note(ed, v)
    local ok, p = pcall(ed.path, ed, v)
    if ok and is_note(p) then
        return p
    end
    return nil
end

-- The offsets of `v`'s fence lines (``` or ~~~ at a line's start), in
-- order, worked out once per revision: found with `string.find`, not a
-- block parse of every line. The first MiB only, as the styling.
-- The end of view `v`'s first MiB, at a character's start (an offset
-- inside a character is no position).
local function first_mib(ed, v)
    local cut = math.min(ed:len(v), 1024 * 1024)
    for k = 0, 3 do
        if pcall(ed.lines, ed, v, { cut - k }) then
            return cut - k
        end
    end
    return cut
end

local function fence_lines(ed, v)
    local p = view_note(ed, v)
    local rev = ed:revision(v)
    local c = p and S.fences[p]
    if c and c.rev == rev then
        return c.list
    end
    local text = ed:text(v, 0, first_mib(ed, v))
    local list = {}
    for _, mark in ipairs({ "```", "~~~" }) do
        local from = 1
        while true do
            local i = string.find(text, mark, from, true)
            if i == nil then
                break
            end
            -- At a line's start, after white space only (as md.block).
            local start = i
            while start > 1 and string.find(string.sub(text, start - 1, start - 1), "^[ \t\r\v\f]$") do
                start -= 1
            end
            if start == 1 or string.sub(text, start - 1, start - 1) == "\n" then
                list[#list + 1] = start - 1
            end
            -- The rest of the line is not another fence.
            local nl = string.find(text, "\n", i, true)
            if nl == nil then
                break
            end
            from = nl + 1
        end
    end
    table.sort(list)
    if p then
        -- Kept for the notes on screen: a long session opens many.
        if S.fences[p] == nil then
            S.fence_count = (S.fence_count or 0) + 1
            if S.fence_count > 64 then
                S.fences, S.fence_count = {}, 1
            end
        end
        S.fences[p] = { rev = rev, list = list }
    end
    return list
end

-- Styles lines `first..last` of view `v` into `by` (scope -> flat
-- ranges) and `deco` (decorate items).
local function style_lines(ed, v, first, last, by, deco, done)
    local spans = ed:line_spans(v, { first, last })
    local from, to = spans[1], spans[4]
    if to - from > 1024 * 1024 then
        return
    end
    -- Inside a fence? The fence lines above, counted.
    local fence = false
    for _, at in ipairs(fence_lines(ed, v)) do
        if at >= from then
            break
        end
        fence = not fence
    end
    local function mark(scope, a, b)
        if b > a then
            local list = by[scope] or {}
            by[scope] = list
            list[#list + 1] = a
            list[#list + 1] = b
        end
    end
    local text = ed:text(v, from, to)
    local at = from
    local n = first
    for line in string.gmatch(text .. "\n", "([^\n]*)\n") do
        if n > last then
            break
        end
        if done[at] then
            -- Styled for another view; a fence still opens or closes.
            if md.block(line).kind == "fence" then
                fence = not fence
            end
        else
            done[at] = true
            local b = md.block(line)
            if b.kind == "fence" then
                fence = not fence
                mark(md.SCOPE.markup, at, at + #line)
            elseif fence then
                deco[#deco + 1] = { line = n, line_scope = "ui.notes.code" }
            else
                local body = 1
                if b.kind == "heading" then
                    mark(md.SCOPE.markup, at, at + b.from - 1)
                    mark("ui.notes.heading", at + b.from - 1, at + #line)
                    body = b.from
                elseif b.kind == "quote" then
                    mark("ui.notes.quote", at, at + #line)
                elseif b.kind == "task" and b.done then
                    mark("ui.notes.done", at + b.from - 1, at + #line)
                elseif b.kind == "hr" then
                    mark(md.SCOPE.markup, at, at + #line)
                end
                if b.kind ~= "hr" then
                    local rest = string.sub(line, body)
                    local base = at + body - 1
                    for _, p in ipairs(md.inline(rest)) do
                        if p.kind ~= "text" then
                            local scope = md.SCOPE[p.kind]
                            if p.kind == "link" and p.target then
                                local _, exists = resolve(ed, p.target)
                                if not exists then
                                    scope = "ui.notes.link.missing"
                                end
                            end
                            mark(scope, base + p.s - 1, base + p.e)
                        end
                    end
                end
            end
        end
        at += #line + 1
        n += 1
    end
end

-- Restyles every view of `v`'s buffer, for the lines each shows.
local function restyle(ed, v)
    local buffer = ed:buffer_of(v)
    if not pcall(ed.unmark, ed, v) then
        return
    end
    if not ed:get("notes-style") then
        return
    end
    local by, deco, done = {}, {}, {}
    for view, lines in pairs(S.shown) do
        local ok, same = pcall(function()
            return ed:buffer_of(view) == buffer
        end)
        if not ok then
            S.shown[view] = nil
        elseif same then
            style_lines(ed, view, lines[1], lines[2], by, deco, done)
        end
    end
    for scope, list in pairs(by) do
        ed:mark(v, list, scope)
    end
    if #deco > 0 then
        ed:decorate(v, deco)
    end
end

-- The views waiting, styled under the command budget: a hook has 1 ms,
-- too little for a screen of a long note.
local function restyle_pending(ed)
    local pending = S.pending
    S.pending = {}
    S.restyling = false
    for _, v in ipairs(pending) do
        -- A view closed since is skipped, not the rest with it.
        if S.shown[v] then
            pcall(restyle, ed, v)
        end
    end
end

ed:on("visible", function(ed, events)
    for _, e in ipairs(events) do
        if view_note(ed, e.view) then
            if not table.find(S.pending, e.view) then
                S.pending[#S.pending + 1] = e.view
            end
            S.shown[e.view] = { e.first, e.last }
        end
    end
    if #S.pending > 0 and not S.restyling then
        S.restyling = true
        ed:after(0, restyle_pending)
    end
end)

-- Restyles every note on screen (the index changed what links resolve to).
local function restyle_all(ed)
    local done = {}
    for view in pairs(S.shown) do
        local ok, b = pcall(ed.buffer_of, ed, view)
        if ok then
            local seen = false
            for _, other in ipairs(done) do
                if other == b then
                    seen = true
                end
            end
            if not seen then
                done[#done + 1] = b
                restyle(ed, view)
            end
        else
            S.shown[view] = nil
        end
    end
end

-- The vault is indexed when the plugin loads; links then resolve.
ed:task(function(ed)
    index(ed)
    restyle_all(ed)
end)

ed:on("view, save", function(ed, events)
    for _, e in ipairs(events) do
        if e.kind == "view-closed" then
            S.shown[e.view] = nil
            -- A note opened again starts again at revision 0: its cached
            -- fences would match a different text.
            S.fences, S.fence_count = {}, 0
            if S.preview and S.preview.note == e.view then
                S.close_preview(ed)
            end
        elseif e.kind == "saved" then
            -- A new note joins the index.
            for _, v in ipairs(ed:views()) do
                local p = view_note(ed, v)
                if p and ed:buffer_of(v) == e.buffer then
                    add_note(p)
                end
            end
            restyle_all(ed)
        end
    end
end)

-- ---- Links under the cursor ----

-- The link at byte `at` of view `v` (or the line's first): {target?, url?}.
-- The offset of the cursor of range `i` (default: the primary): a
-- forward range's head is past its last character, the block cursor.
local function cursor_at(ed, v, i)
    local r = ed:ranges(v)
    i = i or ed:primary(v)
    local a, h = r[i * 2 - 1], r[i * 2]
    if h > a then
        -- The block cursor's character: the last one before the head, at
        -- the first offset before it that is a character's start.
        for k = 1, math.min(4, h - a) do
            if pcall(ed.text, ed, v, h - k, h) then
                return h - k
            end
        end
        return a
    end
    return h
end

local function link_at(ed, v, at)
    local line = ed:lines(v, { at })[1]
    local spans = ed:line_spans(v, { line })
    local text = ed:text(v, spans[1], spans[2])
    local col = at - spans[1] + 1
    local first = nil
    for _, p in ipairs(md.inline(text)) do
        if p.kind == "link" then
            first = first or p
        end
    end
    -- The link whose brackets hold the cursor.
    local pieces = md.inline(text)
    for i, p in ipairs(pieces) do
        if p.kind == "link" then
            local s = pieces[i - 1] and pieces[i - 1].kind == "markup" and pieces[i - 1].s or p.s
            local e = pieces[i + 1] and pieces[i + 1].kind == "markup" and pieces[i + 1].e or p.e
            if p.target and pieces[i - 2] and pieces[i - 2].kind == "markup" and string.sub(text, pieces[i - 2].s, pieces[i - 2].e) == "[[" then
                s = pieces[i - 2].s
            end
            if col >= s and col <= e then
                return p
            end
        end
    end
    return first
end

-- Follows link `l` from note `from` (its path): a wikilink's note (made if
-- missing), or a relative .md link. In a task.
local function follow(ed, l, from)
    if l.target then
        local p, exists = resolve(ed, l.target)
        if p then
            open_note(ed, p, not exists and ("# " .. stem(p) .. "\n\n") or nil)
        end
        return true
    end
    if l.url and not string.match(l.url, "^%a[%w+.-]*:") then
        local target = string.match(l.url, "^([^#]*)")
        local dir = path.parent(from) or vault(ed)
        open_note(ed, path.join(dir, target))
        return true
    end
    if l.url then
        ed:notify("notes: " .. l.url)
        return true
    end
    return false
end

-- `g f` on a link in a note follows it; elsewhere it does what it did.
ed:override("goto-file", "Open the file or note link under the cursor (g f)", function(ed, arg, count)
    local v = ed:focus()
    local p = v and view_note(ed, v)
    if p then
        local l = link_at(ed, v, cursor_at(ed, v))
        if l and (l.target or l.url) then
            ed:task(function(ed)
                ensure_index(ed)
                follow(ed, l, p)
            end)
            return
        end
    end
    ed:run_beneath("goto-file", arg, count)
end)

-- ---- Commands ----

-- Notes the picker previews, at most (each preview is a file read).
local MAX_PREVIEWS = 2000

local function pick_note(ed, title)
    ensure_index(ed)
    local items = {}
    local previews = #S.notes <= MAX_PREVIEWS
    for _, p in ipairs(S.notes) do
        local item = { text = string.sub(relative(ed, p), 1, -4), path = p }
        if previews then
            local text = ed:fs_read(p)
            if type(text) == "string" then
                item.preview = string.sub(text, 1, 4000)
            end
        end
        items[#items + 1] = item
    end
    if #items == 0 then
        ed:notify("notes: no notes in " .. vault(ed))
        return nil
    end
    return ed:pick({ title = title, items = items })
end

ed:command("notes-find", "Find a note in the vault (space n f)", function(ed)
    ed:task(function(ed)
        local item = pick_note(ed, "Notes")
        if item then
            open_note(ed, item.path)
        end
    end)
end)

local function safe_name(title)
    local name = string.gsub(title, "[/\\:%*%?\"<>|]", "-")
    name = string.gsub(string.gsub(name, "^%s+", ""), "%s+$", "")
    return name
end

ed:command("notes-new", "Make a new note (space n n)", function(ed, arg)
    ed:task(function(ed)
        local title = (arg and arg ~= "") and arg or ed:input("new note: ")
        if title == nil or safe_name(title) == "" then
            return
        end
        ensure_index(ed)
        local p = path.join(vault(ed), safe_name(title) .. ".md")
        open_note(ed, p, "# " .. title .. "\n\n")
    end)
end)

ed:command("notes-daily", "Open today's daily note (space n d)", function(ed)
    ed:task(function(ed)
        local day = time.date("%Y-%m-%d")
        local dir = ed:get("notes-daily-dir")
        local p = path.join(vault(ed), dir ~= "" and dir or ".", day .. ".md")
        if dir == "" then
            p = path.join(vault(ed), day .. ".md")
        end
        open_note(ed, p, "# " .. time.date("%A, %B %d, %Y") .. "\n\n")
    end)
end)

-- The notes linking to `p`: {{path, line (0-based), text}}. In a task.
local function backlinks(ed, p)
    local me = string.lower(stem(p))
    local out = {}
    for _, note in ipairs(read_all(ed)) do
        if note.path ~= p then
            local n = 0
            local fence = false
            for line in string.gmatch(note.text .. "\n", "([^\n]*)\n") do
                if md.block(line).kind == "fence" then
                    fence = not fence
                elseif not fence and string.find(line, "[[", 1, true) then
                    for _, target in ipairs(md.links(line)) do
                        local q = resolve(ed, target)
                        if q == p or string.lower(target) == me then
                            out[#out + 1] = { path = note.path, line = n, text = line }
                            break
                        end
                    end
                end
                n += 1
            end
        end
    end
    return out
end

ed:command("notes-backlinks", "Pick a note linking to this one (space n b)", function(ed)
    local v = ed:focus()
    local p = v and view_note(ed, v)
    if p == nil then
        ed:notify("notes: not in a note")
        return
    end
    ed:task(function(ed)
        local list = backlinks(ed, p)
        if #list == 0 then
            ed:notify("notes: no backlinks to " .. stem(p))
            return
        end
        local items = {}
        for _, b in ipairs(list) do
            items[#items + 1] = {
                text = string.sub(relative(ed, b.path), 1, -4),
                detail = (string.gsub(b.text, "^%s+", "")),
                preview = b.text,
                path = b.path,
                line = b.line,
            }
        end
        local item = ed:pick({ title = "Backlinks to " .. stem(p), items = items })
        if item then
            open_note(ed, item.path, nil, item.line)
        end
    end)
end)

ed:command("notes-tags", "Pick a tag, then a note with it (space n t)", function(ed)
    ed:task(function(ed)
        local by = {}
        local names = {}
        for _, note in ipairs(read_all(ed)) do
            for _, tag in ipairs(md.tags(note.text)) do
                if by[tag] == nil then
                    by[tag] = {}
                    names[#names + 1] = tag
                end
                by[tag][#by[tag] + 1] = note.path
            end
        end
        if #names == 0 then
            ed:notify("notes: no tags")
            return
        end
        table.sort(names)
        local items = {}
        for _, tag in ipairs(names) do
            items[#items + 1] = { text = "#" .. tag, detail = #by[tag] .. (#by[tag] == 1 and " note" or " notes"), tag = tag }
        end
        local pick = ed:pick({ title = "Tags", items = items })
        if pick == nil then
            return
        end
        local notes = {}
        for _, p in ipairs(by[pick.tag]) do
            notes[#notes + 1] = { text = string.sub(relative(ed, p), 1, -4), path = p }
        end
        local note = ed:pick({ title = "#" .. pick.tag, items = notes })
        if note then
            open_note(ed, note.path)
        end
    end)
end)

ed:command("notes-link", "Insert a link to a note at the cursor (space n l)", function(ed)
    local v = ed:focus()
    if v == nil then
        return
    end
    ed:task(function(ed)
        local item = pick_note(ed, "Link to")
        if item == nil then
            return
        end
        local at = cursor_at(ed, v)
        local link = "[[" .. stem(item.path) .. "]]"
        local rev = ed:revision(v)
        ed:propose(v, rev, { at, at, link })
    end)
end)

ed:command("notes-task", "Toggle the task on each cursor's line (space n x)", function(ed)
    local v = ed:focus()
    if v == nil then
        return
    end
    local heads = {}
    for i = 1, #ed:ranges(v) / 2 do
        heads[#heads + 1] = cursor_at(ed, v, i)
    end
    local lines = ed:lines(v, heads)
    local seen, edits = {}, {}
    table.sort(lines)
    for _, line in ipairs(lines) do
        if not seen[line] then
            seen[line] = true
            local spans = ed:line_spans(v, { line })
            -- The line without its break: an empty line's indent is "".
            local text = string.gsub(ed:text(v, spans[1], spans[2]), "\r?\n$", "")
            local b = md.block(text)
            if b.kind == "task" then
                local box = string.find(text, "[", 1, true)
                local new = b.done and " " or "x"
                edits[#edits + 1] = spans[1] + box
                edits[#edits + 1] = spans[1] + box + 1
                edits[#edits + 1] = new
            elseif b.kind == "bullet" then
                edits[#edits + 1] = spans[1] + b.from - 1
                edits[#edits + 1] = spans[1] + b.from - 1
                edits[#edits + 1] = "[ ] "
            else
                local indent = #(string.match(text, "^%s*") or "")
                edits[#edits + 1] = spans[1] + indent
                edits[#edits + 1] = spans[1] + indent
                edits[#edits + 1] = "- [ ] "
            end
        end
    end
    if #edits > 0 then
        ed:propose(v, ed:revision(v), edits)
    end
end)

-- ---- The reading view ----

local function render_preview(ed)
    local P = S.preview
    if P == nil or not (pcall(ed.panel_pane, ed, P.panel, 1)) then
        return
    end
    local ok, n = pcall(ed.len, ed, P.note)
    if not ok then
        return
    end
    local text = ed:text(P.note, 0, first_mib(ed, P.note))
    local out = md.render(text)
    ed:set_text(S.pbuf, out.text)
    P.links = out.links
    local v = ed:panel_pane(P.panel, 1)
    ed:unmark(v)
    -- A link to a missing note in its own scope, as in the note.
    local missing = {}
    for _, l in ipairs(out.links) do
        if l.target then
            local _, exists = resolve(ed, l.target)
            if not exists then
                missing[l[1] .. ":" .. l[2]] = true
            end
        end
    end
    local by = {}
    for _, s in ipairs(out.styles) do
        if s[1] == "ui.notes.link" and missing[s[2] .. ":" .. s[3]] then
            s = { "ui.notes.link.missing", s[2], s[3] }
        end
        if s[3] > s[2] then
            local list = by[s[1]] or {}
            by[s[1]] = list
            list[#list + 1] = s[2]
            list[#list + 1] = s[3]
        end
    end
    for scope, list in pairs(by) do
        pcall(ed.mark, ed, v, list, scope)
    end
end

function S.close_preview(ed)
    local P = S.preview
    if P == nil then
        return
    end
    if P.hook then
        ed:off(P.hook)
    end
    if P.timer then
        P.timer:cancel()
    end
    pcall(ed.panel_close, ed, P.panel)
    S.preview = nil
end

ed:command("notes-preview", "Toggle the reading view of this note (space n p)", function(ed)
    if S.preview then
        S.close_preview(ed)
        return
    end
    local v = ed:focus()
    local p = v and view_note(ed, v)
    if p == nil then
        ed:notify("notes: not in a note")
        return
    end
    local panel = ed:panel({
        kind = "dock",
        side = "right",
        size = "45%",
        title = "Reading: " .. stem(p),
        header = "ret follow  q close",
        panes = { { buffer = S.pbuf } },
    })
    ed:set("soft-wrap", true, ed:panel_pane(panel, 1))
    S.preview = { panel = panel, note = v, path = p, links = {} }
    -- It follows the note's edits, a moment after the last.
    S.preview.hook = ed:on("document", { buffer = ed:buffer_of(v) }, function(ed)
        local P = S.preview
        if P == nil then
            return
        end
        if P.timer then
            P.timer:cancel()
        end
        P.timer = ed:after(150, function(ed)
            P.timer = nil
            render_preview(ed)
        end)
    end)
    render_preview(ed)
end)

ed:command("notes-do", "A notes reading-view key's action (bound there)", function(ed, arg)
    local P = S.preview
    if P == nil then
        return
    end
    if arg == "close" then
        S.close_preview(ed)
    elseif arg == "follow" then
        local v = ed:panel_pane(P.panel, 1)
        local at = cursor_at(ed, v)
        local line = ed:lines(v, { at })[1]
        local spans = ed:line_spans(v, { line })
        local pick = nil
        for _, l in ipairs(P.links) do
            if at >= l[1] and at < l[2] then
                pick = l
                break
            end
            if pick == nil and l[1] >= spans[1] and l[1] < spans[2] then
                pick = l
            end
        end
        if pick then
            ed:task(function(ed)
                ensure_index(ed)
                follow(ed, pick, P.path)
            end)
        end
    end
end)

ed:bind_local(S.pbuf, "normal", {
    ret = "notes-do follow",
    q = "notes-do close",
})

-- Notes' links and tags for other plugins.
ed:provide("notes", {
    vault = function(ed)
        return vault(ed)
    end,
    render = function(ed, text)
        return md.render(text).text
    end,
})
