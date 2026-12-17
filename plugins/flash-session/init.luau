-- Sessions: named sets of files, reopened with the splits and cursors they
-- had. Each is `sessions/<name>.json` in the plugin's data directory. While
-- one is active, every file shown joins it and it saves itself.

local ed = ...

local AUTOSAVE_MS = 1200
-- How long files may take to load before a session counts as opened without
-- them (one that cannot be read never gets a view).
local OPEN_MS = 3000

ed:option({
    name = "session-autosave",
    doc = "Save the active session as files are shown, closed and saved",
    kind = "bool",
    default = true,
})

-- The active session, or nil:
--   name, dir    what it is called and where it was started
--   files        its files' paths, in the order they joined
--   tracked      the same, as a set
--   removed      files taken out: shown again, they stay out
--   tiles        the files on screen, in tiling order
--   cursors      {ranges, primary} by path
--   focused      the focused file's path
local session = nil

-- The session being opened, or nil: {waiting, tiles, message}, the files with
-- no view yet and, once every file is asked for, the tiles it should end with
-- and what to say then (a file that loads clears the message). Until it ends,
-- what is on screen is partly the last session's and must not be recorded.
local opening = nil

local autosave = nil

-- ---- What is open ----

local function new_session(name, dir)
    return {
        name = name,
        dir = dir or path.start(),
        files = {},
        tracked = {},
        removed = {},
        tiles = {},
        cursors = {},
        focused = nil,
    }
end

local function track(s, p)
    if not s.tracked[p] and not s.removed[p] then
        s.tracked[p] = true
        s.files[#s.files + 1] = p
    end
end

-- The files of `views`, each once.
local function paths_of(ed, views)
    local out, seen = {}, {}
    for _, v in ipairs(views) do
        local p = ed:path(v)
        if p ~= nil and not seen[p] then
            seen[p] = true
            out[#out + 1] = p
        end
    end
    return out
end

local function focused_path(ed)
    local v = ed:focus()
    return v and ed:path(v)
end

-- Records the files on screen. Not `ed:views()`: a hidden buffer may be
-- another session's.
local function note_tiles(ed)
    local tiles = paths_of(ed, ed:tiles())
    if #tiles == 0 then
        return
    end
    session.tiles = tiles
    for _, p in ipairs(tiles) do
        track(session, p)
    end
    session.focused = focused_path(ed) or session.focused
end

local function note_cursors(ed)
    local function note(views)
        for _, v in ipairs(views) do
            local p = ed:path(v)
            if p ~= nil and session.tracked[p] then
                session.cursors[p] = { ranges = ed:ranges(v), primary = ed:primary(v) }
            end
        end
    end
    note(ed:views())
    -- Over those of hidden views of the same files.
    note(ed:tiles())
end

local function place_cursor(ed, v, cursor)
    local len = ed:len(v)
    local ranges = {}
    for i, at in ipairs(cursor.ranges) do
        ranges[i] = math.min(at, len)
    end
    -- Refused where the file's text changed and an offset is now inside a
    -- character: the cursor stays at the start.
    pcall(ed.set_ranges, ed, v, ranges, cursor.primary)
end

-- ---- Files on disk (in a task) ----

-- `raw` as a file name: no separators, and no leading dot (a hidden file is
-- not listed). Nil if nothing is left.
local function clean_name(raw)
    local name = string.gsub(raw or "", "^%s+", "")
    name = string.gsub(name, "%s+$", "")
    name = string.gsub(name, "%s+", "-")
    name = string.gsub(name, "[^%w._-]", "")
    name = string.gsub(name, "^%.+", "")
    return name ~= "" and name or nil
end

local function sessions_dir(ed)
    return path.join(ed:data_dir(), "sessions")
end

local function session_file(ed, name)
    return path.join(sessions_dir(ed), name .. ".json")
end

-- What is saved of the active session, as it is now.
local function snapshot(ed)
    if opening == nil then
        note_tiles(ed)
        note_cursors(ed)
    end
    local s = session
    local tiles = {}
    for _, p in ipairs(s.tiles) do
        if s.tracked[p] then
            tiles[#tiles + 1] = p
        end
    end
    return {
        version = 1,
        name = s.name,
        dir = s.dir,
        updated_at = time.now(),
        files = table.clone(s.files),
        tiles = tiles,
        cursors = table.clone(s.cursors),
        focused = s.tracked[s.focused or ""] and s.focused or nil,
    }
end

local function write(ed, data)
    local ok, why = ed:fs_mkdir(sessions_dir(ed))
    if ok then
        ok, why = ed:fs_write(session_file(ed, data.name), json.encode(data))
    end
    if not ok then
        ed:notify(`session: "{data.name}" not saved: {why}`)
    end
    return ok
end

local function strings(value)
    local out = {}
    for _, item in ipairs(type(value) == "table" and value or {}) do
        if type(item) == "string" then
            out[#out + 1] = item
        end
    end
    return out
end

local function whole(n, least)
    return type(n) == "number" and n >= least and n % 1 == 0
end

local function valid_cursor(c)
    if type(c) ~= "table" or type(c.ranges) ~= "table" then
        return false
    end
    local n = #c.ranges
    for _, at in ipairs(c.ranges) do
        if not whole(at, 0) then
            return false
        end
    end
    return n >= 2 and n % 2 == 0 and whole(c.primary, 1) and c.primary <= n / 2
end

-- The saved session `name`, its fields checked (the file may have been
-- edited), or nil and why.
local function read(ed, name)
    local text, why = ed:fs_read(session_file(ed, name))
    if text == nil then
        return nil, why
    end
    local ok, data = pcall(json.decode, text)
    if not ok or type(data) ~= "table" then
        return nil, "not a session file"
    end
    local cursors = {}
    for p, c in pairs(type(data.cursors) == "table" and data.cursors or {}) do
        if valid_cursor(c) then
            cursors[p] = c
        end
    end
    return {
        name = name,
        dir = type(data.dir) == "string" and data.dir or nil,
        updated_at = type(data.updated_at) == "number" and data.updated_at or 0,
        files = strings(data.files),
        tiles = strings(data.tiles),
        cursors = cursors,
        focused = type(data.focused) == "string" and data.focused or nil,
    }
end

-- Every saved session, the last used first.
local function saved_sessions(ed)
    local out = {}
    for _, entry in ipairs(ed:fs_list(sessions_dir(ed)) or {}) do
        local name = string.match(entry.name, "^(.+)%.json$")
        local data = name and read(ed, name)
        if data then
            out[#out + 1] = data
        end
    end
    table.sort(out, function(a, b)
        if a.updated_at ~= b.updated_at then
            return a.updated_at > b.updated_at
        end
        return a.name < b.name
    end)
    return out
end

-- ---- The active session ----

local function set_session(ed, s)
    session = s
    opening = nil
    ed:refresh_segments()
end

-- Saves the active session before another takes its place.
local function save_active(ed)
    if session ~= nil and ed:get("session-autosave") then
        write(ed, snapshot(ed))
    end
end

local function save_soon(ed)
    if session == nil or autosave ~= nil or not ed:get("session-autosave") then
        return
    end
    autosave = ed:after(AUTOSAVE_MS, function(ed)
        autosave = nil
        if session == nil or opening ~= nil or not ed:get("session-autosave") then
            return
        end
        local data = snapshot(ed)
        ed:task(function(ed)
            write(ed, data)
        end)
    end)
end

local function same(a, b)
    if #a ~= #b then
        return false
    end
    for i, item in ipairs(a) do
        if item ~= b[i] then
            return false
        end
    end
    return true
end

-- Ends the opening once every file has a view and the tiles are the
-- session's, or at once with `now`.
local function finish_opening(ed, now)
    for _, v in ipairs(ed:views()) do
        local p = ed:path(v)
        if p ~= nil then
            opening.waiting[p] = nil
        end
    end
    local tiles = ed:tiles()
    local arrived = opening.tiles ~= nil
        and next(opening.waiting) == nil
        and same(paths_of(ed, tiles), opening.tiles)
    if not arrived and not now then
        return
    end
    local message = opening.message
    opening = nil
    for _, v in ipairs(tiles) do
        if ed:path(v) == session.focused then
            ed:set_focus(v)
            break
        end
    end
    ed:notify(message or `session "{session.name}": not all files opened`)
end

-- Opens `data`, a saved session, in place of the active one (in a task).
local function open_session(ed, data)
    -- The active session opened again goes back to what was saved.
    if session ~= nil and session.name ~= data.name then
        save_active(ed)
    end
    -- The last used is the one `session-reopen` opens.
    data.version = 1
    data.updated_at = time.now()
    write(ed, data)

    local s = new_session(data.name, data.dir)
    for _, p in ipairs(data.files) do
        track(s, p)
    end
    for _, p in ipairs(data.tiles) do
        if s.tracked[p] then
            s.tiles[#s.tiles + 1] = p
        end
    end
    if #s.tiles == 0 then
        s.tiles[1] = s.tracked[data.focused or ""] and data.focused or s.files[1]
    end
    s.cursors = data.cursors
    s.focused = data.focused or s.tiles[1]
    set_session(ed, s)

    local mine = { waiting = table.clone(s.tracked) }
    opening = mine
    -- Before anything below can fail: an opening that never ended would
    -- leave the session recording nothing.
    ed:after(OPEN_MS, function(ed)
        if opening == mine then
            finish_opening(ed, true)
        end
    end)

    -- The other tiles' buffers stay open.
    ed:run("only")
    local has_view = {}
    for _, v in ipairs(ed:views()) do
        local p = ed:path(v)
        if p ~= nil then
            has_view[p] = true
            if s.cursors[p] then
                place_cursor(ed, v, s.cursors[p])
            end
        end
    end

    local refused, why = 0, nil
    -- Asks for `p`; it is shown when it has loaded, after those asked before.
    local function ask(p, target)
        local ok, e = ed:open(p, { target = target })
        if not ok then
            refused += 1
            why = why or e
            mine.waiting[p] = nil
        end
        return ok
    end

    local is_tile = {}
    for _, p in ipairs(s.tiles) do
        is_tile[p] = true
    end
    -- Hidden files first: each takes the tile until the next.
    local first_is_shown = focused_path(ed) == s.tiles[1]
    for _, p in ipairs(s.files) do
        if not is_tile[p] and not has_view[p] and ask(p, "here") then
            first_is_shown = false
        end
    end
    local tiles = {}
    for _, p in ipairs(s.tiles) do
        local shown = #tiles == 0 and p == s.tiles[1] and first_is_shown
        if shown or ask(p, #tiles == 0 and "here" or "vsplit") then
            tiles[#tiles + 1] = p
        end
    end

    -- Another session may have been opened while this one was asking.
    if opening ~= mine then
        return
    end
    mine.tiles = tiles
    mine.message = `session "{s.name}": `
        .. (refused > 0 and `{refused} of {#s.files} files not opened: {why}` or `{#s.files} files`)
    finish_opening(ed, #tiles == 0)
end

-- A saved session picked from a list, or nil (in a task).
local function pick_session(ed, title)
    local items = {}
    for _, s in ipairs(saved_sessions(ed)) do
        local when = time.date("%Y-%m-%d %H:%M", s.updated_at)
        local active = session ~= nil and session.name == s.name
        local preview = { s.dir or "", "" }
        for _, p in ipairs(s.files) do
            preview[#preview + 1] = (p == s.focused and "* " or "  ") .. p
        end
        items[#items + 1] = {
            text = s.name,
            detail = `{#s.files} files  {when}{active and "  active" or ""}`,
            preview = table.concat(preview, "\n"),
            session = s,
        }
    end
    if #items == 0 then
        ed:notify("session: none saved (session-start makes one)")
        return nil
    end
    local item = ed:pick({ title = title, items = items })
    return item and item.session
end

-- The name in `arg`, else asked for; nil when there is none to use.
local function ask_name(ed, arg, prompt)
    if arg == nil or arg == "" then
        local default = clean_name(path.name(path.start())) or "default"
        arg = ed:input({ prompt = prompt, default = default })
        if arg == nil then
            return nil
        end
    end
    local name = clean_name(arg)
    if name == nil then
        ed:notify("session: a name has letters, digits, `.`, `_` or `-`")
    end
    return name
end

local function may_replace(ed, name)
    if ed:fs_read(session_file(ed, name)) == nil then
        return true
    end
    return ed:confirm(`Session "{name}" exists; replace it?`)
end

local function save_and_tell(ed)
    local data = snapshot(ed)
    if write(ed, data) then
        ed:notify(`session "{data.name}" saved: {#data.files} files`)
    end
end

-- Starts session `name` with every open file (in a task).
local function start(ed, name)
    if not may_replace(ed, name) then
        return
    end
    save_active(ed)
    local s = new_session(name)
    for _, p in ipairs(paths_of(ed, ed:views())) do
        track(s, p)
    end
    set_session(ed, s)
    save_and_tell(ed)
end

-- ---- Hooks and the status line ----

ed:segment("session", function()
    return session and "session:" .. session.name
end)

ed:on("view, view-focus, save", function(ed, events)
    if session == nil then
        return
    end
    if opening ~= nil then
        for _, e in ipairs(events) do
            if e.kind == "view-opened" then
                local p = ed:path(e.view)
                if p ~= nil and session.cursors[p] then
                    place_cursor(ed, e.view, session.cursors[p])
                end
            end
        end
        finish_opening(ed, false)
        return
    end
    save_soon(ed)
    note_tiles(ed)
end)

-- ---- Commands ----

local function task_command(name, doc, fn)
    ed:command(name, doc, function(ed, arg)
        ed:task(function(ed)
            fn(ed, arg)
        end)
    end)
end

-- As `task_command`, for one that needs an active session.
local function active_command(name, doc, fn)
    task_command(name, doc, function(ed, arg)
        if session == nil then
            ed:notify("session: none active (session-start makes one)")
            return
        end
        fn(ed, arg)
    end)
end

task_command("session-start", "Start a named session with the open files", function(ed, arg)
    local name = ask_name(ed, arg, "Start session: ")
    if name == nil then
        return
    end
    if session ~= nil and session.name == name then
        save_and_tell(ed)
    else
        start(ed, name)
    end
end)

task_command("session-save", "Save the session, or save it under another name", function(ed, arg)
    local name = session and session.name
    if name == nil or (arg ~= nil and arg ~= "") then
        name = ask_name(ed, arg, "Save session as: ")
        if name == nil then
            return
        end
    end
    if session == nil then
        start(ed, name)
        return
    end
    if session.name ~= name then
        if not may_replace(ed, name) or session == nil then
            return
        end
        save_active(ed)
        session.name = name
        ed:refresh_segments()
    end
    save_and_tell(ed)
end)

local function pick_and_open(ed)
    local data = pick_session(ed, "Open session")
    if data ~= nil then
        open_session(ed, data)
    end
end

task_command("session-pick", "Pick a saved session and open it", pick_and_open)

task_command("session-open", "Open a saved session by name, or pick one", function(ed, arg)
    if arg == nil or arg == "" then
        pick_and_open(ed)
        return
    end
    local name = clean_name(arg) or ""
    local data, why = read(ed, name)
    if data == nil then
        ed:notify(`session: cannot open "{name}": {why}`)
        return
    end
    open_session(ed, data)
end)

task_command("session-reopen", "Open the session used last", function(ed)
    local data = saved_sessions(ed)[1]
    if data == nil then
        ed:notify("session: none saved (session-start makes one)")
        return
    end
    open_session(ed, data)
end)

active_command("session-add", "Put the files on screen into the session", function(ed)
    for _, p in ipairs(paths_of(ed, ed:tiles())) do
        session.removed[p] = nil
        track(session, p)
    end
    save_and_tell(ed)
end)

active_command("session-remove", "Take a file out of the session", function(ed)
    local s = session
    local items = {}
    for _, p in ipairs(s.files) do
        items[#items + 1] = { text = path.name(p), detail = p, path = p }
    end
    local item = ed:pick({ title = `Remove from "{s.name}"`, items = items })
    -- The session may have changed while the list was open.
    if item == nil or session ~= s or not s.tracked[item.path] then
        return
    end
    table.remove(s.files, table.find(s.files, item.path))
    s.tracked[item.path] = nil
    s.cursors[item.path] = nil
    s.removed[item.path] = true
    save_and_tell(ed)
end)

task_command("session-delete", "Delete a saved session", function(ed, arg)
    local name = clean_name(arg)
    if name == nil then
        local data = pick_session(ed, "Delete session")
        name = data and data.name
    end
    if name == nil or not ed:confirm(`Delete session "{name}"?`) then
        return
    end
    local ok, why = ed:fs_remove(session_file(ed, name))
    if not ok then
        ed:notify(`session: "{name}" not deleted: {why}`)
        return
    end
    if session ~= nil and session.name == name then
        set_session(ed, nil)
    end
    ed:notify(`session "{name}" deleted`)
end)

active_command("session-stop", "Save and leave the session; its files stay open", function(ed)
    local name = session.name
    local data = ed:get("session-autosave") and snapshot(ed)
    set_session(ed, nil)
    if data and not write(ed, data) then
        return
    end
    ed:notify(`session "{name}" {data and "saved and " or ""}left`)
end)

ed:command("session-status", "Show the session's name and file count", function(ed)
    if session == nil then
        ed:notify("session: none active (session-start makes one)")
        return
    end
    local autosave_is = ed:get("session-autosave") and "on" or "off"
    ed:notify(`session "{session.name}": {#session.files} files, autosave {autosave_is}`)
end)
