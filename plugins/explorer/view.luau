-- The explorer's panel (design "Explorer (13a)"), as yazi's: full screen
-- over the text area, three columns, parent (1/8), current (4/8,
-- primary) and preview (the rest); only the current one under 85
-- columns. The directory on the first row, the keys on the last,
-- directories in `ui.directory`. Laid out by Flash; this module only says
-- what is in it.

local list = require("./list")

local M = {}

M.FOOTER = "[a] New  [r] Rename  [d] Trash  [space] Mark  [C-v] VSplit  [?] Keys"

M.KEYS = table.concat({
    "j k  gg G  C-d C-u     move, first/last, page",
    "l right ret            enter a directory, open a file",
    "h left -               parent directory",
    "C-s / C-v              open in a split / vsplit",
    ".  /  R                hidden files / filter names / refresh",
    "a                      create (a name ending in / is a directory)",
    "r                      rename or move",
    "space                  mark (several at once)",
    "y  x  p                yank (copy) / cut / paste here",
    "d                      move to the trash (asks first)",
    "D                      delete permanently (asks first)",
    "Y                      copy the path to the clipboard",
    "~                      home directory",
    "q esc                  close (space e outside the explorer)",
}, "\n")

-- The three scratch buffers, made once and kept while the plugin is loaded.
function M.buffers(ed)
    local function buf(name)
        return ed:buffer({ name = "explorer://" .. name, text = "", read_only = true })
    end
    return { parent = buf("parent"), current = buf("current"), preview = buf("preview") }
end

-- Opens the panel; returns it, focused on the current pane.
function M.open(ed, bufs)
    local panel = ed:panel({
        kind = "full",
        title = "Explorer",
        footer = M.FOOTER,
        collapse_below = 85,
        panes = {
            { buffer = bufs.parent, width = "12%" },
            { buffer = bufs.current, width = "50%", primary = true },
            { buffer = bufs.preview },
        },
        focus = 2,
    })
    for i = 1, 2 do
        ed:set("cursor-line", true, ed:panel_pane(panel, i))
    end
    return panel
end

-- Whether `panel` is still open (a pane's view closed closes it).
function M.alive(ed, panel)
    if panel == nil then
        return false
    end
    return (pcall(ed.panel_pane, ed, panel, 2))
end

-- `dir` for the header: under the home directory as ~/…
function M.display(dir)
    local home = path.home()
    if dir == home then
        return "~"
    end
    if string.sub(dir, 1, #home + 1) == home .. "/" then
        return "~" .. string.sub(dir, #home + 1)
    end
    return dir
end

-- The 1-based line of the cursor in pane view `v`.
function M.line(ed, v)
    local r = ed:ranges(v)
    return ed:lines(v, { r[2] })[1] + 1
end

-- Puts the cursor of pane view `v` on 1-based line `i`.
function M.go(ed, v, i)
    local n = ed:line_count(v)
    if i < 1 then
        i = 1
    end
    if i > n then
        i = n
    end
    local spans = ed:line_spans(v, { i - 1 })
    ed:set_ranges(v, { spans[1], spans[1] })
end

-- The most directory rows a pane colors: a huge directory stays cheap.
local DIR_MARKS = 2000

-- Draws the directories among `entries` (shown as `rows`) in pane view
-- `v` in `ui.directory`.
local function mark_dirs(ed, v, entries, rows)
    ed:unmark(v)
    local ranges = {}
    local at = 0
    for i, row in ipairs(rows) do
        local e = entries[i]
        if e and e.kind == "dir" and #ranges < 2 * DIR_MARKS then
            -- After the two cells of the mark column.
            table.insert(ranges, at + 2)
            table.insert(ranges, at + #row)
        end
        at += #row + 1
    end
    if #ranges > 0 then
        ed:mark(v, ranges, "ui.directory")
    end
end

-- Fills the parent and current panes from the state `s`, the cursor on
-- `select` (an index), and sets the header.
function M.render(ed, s, select)
    local shown = s.shown
    local rows = list.rows(shown, s.marks)
    if #rows == 0 then
        rows = { s.placeholder or "  (empty)" }
    end
    ed:set_text(s.bufs.current, table.concat(rows, "\n"))
    local prows = {}
    for i, e in ipairs(s.parent_entries) do
        prows[i] = list.row(e, false)
    end
    ed:set_text(s.bufs.parent, table.concat(prows, "\n"))
    local current = ed:panel_pane(s.panel, 2)
    mark_dirs(ed, current, shown, rows)
    M.go(ed, current, select or 1)
    local parent = ed:panel_pane(s.panel, 1)
    mark_dirs(ed, parent, s.parent_entries, prows)
    M.go(ed, parent, list.find(s.parent_entries, path.name(s.dir)))
    M.header(ed, s)
end

-- The header: the directory, the filter if any, and `n/m`.
function M.header(ed, s)
    local n = 0
    if #s.shown > 0 then
        n = M.line(ed, ed:panel_pane(s.panel, 2))
    end
    local filter = s.filter and ("  /" .. s.filter) or ""
    ed:panel_set(s.panel, {
        header = M.display(s.dir) .. filter .. "  " .. n .. "/" .. #s.shown,
    })
end

return M
