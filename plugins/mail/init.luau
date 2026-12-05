-- mail (Stage 14): email on `space i` (inbox), as Emacs's notmuch.el: a float with
-- the threads a search finds beside the selected thread, tags for state
-- (unread, inbox, flagged, deleted), and compose and reply in a buffer
-- sent with `C-c C-c`.
--
-- The backend is notmuch (`mail-backend`), its program `mail-program`;
-- mail goes out through a sendmail-compatible program (`mail-send`,
-- default `sendmail`, run with `-t -i`). Fetching mail is notmuch's
-- (`notmuch new` after mbsync, offlineimap, ...), not this plugin's.
--
-- Grants: `[plugins.mail] allow = ["run:notmuch", "run:sendmail"]` (the
-- programs it runs; none by default).

local ed = ...
local message = require("./message")
local backends = { notmuch = require("./notmuch") }

ed:option({ name = "mail-backend", doc = "The mail backend (notmuch).", kind = "string", default = "notmuch", max_len = 64 })
ed:option({ name = "mail-program", doc = "The backend's program (empty: notmuch).", kind = "string", default = "", max_len = 1024 })
ed:option({ name = "mail-send", doc = "The program mail is sent through, run with -t (sendmail, msmtp).", kind = "string", default = "sendmail", max_len = 1024 })
ed:option({ name = "mail-from", doc = "Your From address, e.g. 'Ada <ada@example.org>'.", kind = "string", default = "", max_len = 512 })
ed:option({ name = "mail-query", doc = "The search `space i` starts with.", kind = "string", default = "tag:inbox", max_len = 1024 })
ed:option({ name = "mail-limit", doc = "Threads a search shows, at most.", kind = "int", min = 1, max = 5000, default = 200 })

local FOOTER = "[ret] Read  [s] Search  [c] Compose  [r] Reply  [R] Reply all  [a] Archive  [u] Unread  [f] Flag  [d] Delete  [g] Refresh  [q] Close"

local S = {
    list = ed:buffer({ name = "mail://threads", text = "", read_only = true }),
    view = ed:buffer({ name = "mail://thread", text = "", read_only = true }),
    draft = ed:buffer({ name = "mail://draft", text = "" }),
    panel = nil,
    compose = nil,
    query = nil,
    threads = {},
    shown = nil,
    messages = nil,
    -- The draft's In-Reply-To and References.
    extra = {},
    showing = false,
}

local function backend(ed)
    local b = backends[ed:get("mail-backend")]
    if b == nil then
        ed:notify("mail: no backend " .. ed:get("mail-backend"))
    end
    return b
end

local function opts(ed)
    local p = ed:get("mail-program")
    return {
        program = p ~= "" and p or nil,
        send = ed:get("mail-send"),
        -- Its own directory: it reads no files of the user's.
        cwd = ed:data_dir(),
    }
end

local function alive(ed)
    return S.panel ~= nil and (pcall(ed.panel_pane, ed, S.panel, 1))
end

local function selected(ed)
    if not alive(ed) then
        return nil
    end
    local v = ed:panel_pane(S.panel, 1)
    local line = ed:lines(v, { ed:ranges(v)[2] })[1] + 1
    return S.threads[line], line
end

local pad = message.pad

-- The list pane: one line a thread.
local function draw_list(ed, at)
    local lines = {}
    local unread = {}
    local offset = 0
    for i, t in ipairs(S.threads) do
        local count = (t.total and t.total > 1) and ("(" .. t.total .. ")") or ""
        local tags = {}
        for _, tag in ipairs(t.tags) do
            if tag ~= "inbox" and tag ~= "unread" and tag ~= "attachment" and tag ~= "replied" then
                tags[#tags + 1] = tag
            end
        end
        local line = pad(t.date, 12) .. " " .. pad(t.authors, 20) .. " " .. count .. (count ~= "" and " " or "")
            .. t.subject .. (#tags > 0 and ("  (" .. table.concat(tags, " ") .. ")") or "")
        lines[i] = line
        if t.unread then
            unread[#unread + 1] = offset
            unread[#unread + 1] = offset + #line
        end
        offset += #line + 1
    end
    if #lines == 0 then
        lines[1] = "  (no threads match " .. tostring(S.query) .. ")"
    end
    ed:set_text(S.list, table.concat(lines, "\n"))
    local v = ed:panel_pane(S.panel, 1)
    ed:unmark(v)
    if #unread > 0 then
        ed:mark(v, unread, "ui.mail.unread")
    end
    at = math.max(1, math.min(at or 1, ed:line_count(v)))
    local spans = ed:line_spans(v, { at - 1 })
    ed:set_ranges(v, { spans[1], spans[1] })
    ed:panel_set(S.panel, { header = tostring(S.query) .. "  " .. #S.threads .. " threads" })
end

-- The thread pane: the selected thread's messages. In a task.
local function show(ed)
    local t = selected(ed)
    if t == nil then
        ed:set_text(S.view, "")
        S.shown, S.messages = nil, nil
        return
    end
    if S.shown == t.id then
        return
    end
    local b = backend(ed)
    if b == nil then
        return
    end
    local messages, why = b.show(ed, opts(ed), t.id)
    if not alive(ed) then
        return
    end
    if messages == nil then
        ed:set_text(S.view, "(" .. tostring(why) .. ")")
        return
    end
    -- The cursor may have moved on while notmuch ran.
    local now = selected(ed)
    if now == nil or now.id ~= t.id then
        return
    end
    S.shown, S.messages = t.id, messages
    local r = message.render(messages)
    ed:set_text(S.view, r.text)
    local v = ed:panel_pane(S.panel, 2)
    ed:unmark(v)
    local flat = {}
    for _, h in ipairs(r.headers) do
        flat[#flat + 1] = h[1]
        flat[#flat + 1] = h[2]
    end
    if #flat > 0 then
        ed:mark(v, flat, "ui.mail.header")
    end
end

local function show_soon(ed)
    if S.showing then
        S.again = true
        return
    end
    S.showing = true
    ed:task(function(ed)
        repeat
            S.again = false
            local ok, err = pcall(show, ed)
            if not ok and alive(ed) then
                ed:set_text(S.view, "(" .. tostring(err) .. ")")
            end
        until not S.again or not alive(ed)
        S.showing = false
    end)
end

-- Runs the search `query` into the list. In a task.
local function search(ed, query, at)
    local b = backend(ed)
    if b == nil then
        return
    end
    S.query = query
    local threads, why = b.search(ed, opts(ed), query, ed:get("mail-limit"))
    if not alive(ed) then
        return
    end
    if threads == nil then
        S.threads = {}
        draw_list(ed, 1)
        ed:set_text(S.view, "(" .. tostring(why) .. ")")
        ed:notify("mail: " .. tostring(why))
        return
    end
    S.threads = threads
    S.shown = nil
    draw_list(ed, at)
    show_soon(ed)
end

local function open_panel(ed)
    S.panel = ed:panel({
        kind = "float",
        title = "Mail",
        footer = FOOTER,
        collapse_below = 100,
        panes = {
            { buffer = S.list, width = "45%", primary = true },
            { buffer = S.view },
        },
        focus = 1,
    })
    ed:set("cursor-line", true, ed:panel_pane(S.panel, 1))
    ed:set("soft-wrap", true, ed:panel_pane(S.panel, 2))
end

local function close_panel(ed)
    if S.panel ~= nil then
        pcall(ed.panel_close, ed, S.panel)
    end
    S.panel = nil
end

-- ---- Composing ----

local function close_compose(ed)
    if S.compose then
        pcall(ed.panel_close, ed, S.compose)
    end
    S.compose = nil
end

-- After a draft is sent or abandoned: the mail float again, if writing
-- closed it.
local function reopen(ed)
    if S.reopen then
        S.reopen = false
        open_panel(ed)
        ed:task(function(ed)
            search(ed, S.query or ed:get("mail-query"), 1)
        end)
    end
end

-- Opens the draft `text` (with `extra` headers kept aside) for writing.
-- The mail float closes (a float covers a dock), and comes back after.
local function compose(ed, text, extra)
    close_compose(ed)
    if alive(ed) then
        S.reopen = true
        close_panel(ed)
    end
    ed:set_text(S.draft, text)
    S.extra = extra or {}
    S.compose = ed:panel({
        kind = "dock",
        side = "bottom",
        size = "50%",
        title = "Compose",
        header = "C-c C-c send  C-c C-k abandon",
        panes = { { buffer = S.draft } },
        focus = 1,
    })
    local v = ed:panel_pane(S.compose, 1)
    -- The separator line cannot be edited (a read-only mark).
    local at = string.find(text, message.SEPARATOR, 1, true)
    if at then
        ed:mark(v, { at - 1, at - 1 + #message.SEPARATOR }, "ui.mail.header", { read_only = true })
    end
    -- The cursor on the first empty header (To), else the body.
    local to = string.find(text, "\nTo: \n", 1, true)
    -- (`at` is 1-based: the body starts at `at + #SEPARATOR`, 0-based.)
    local cursor = to and (to + 4) or (at and (at + #message.SEPARATOR) or #text)
    cursor = math.min(cursor, #text)
    ed:set_ranges(v, { cursor, cursor })
end

local function new_draft(ed)
    compose(ed, message.draft({ From = ed:get("mail-from"), To = "", Cc = "", Subject = "" }, "\n"))
end

local function reply(ed, all)
    local messages = S.messages
    if messages == nil or #messages == 0 then
        ed:notify("mail: no message to reply to")
        return
    end
    local m = messages[#messages]
    local text, extra = message.reply(m, ed:get("mail-from"), all)
    compose(ed, text, extra)
end

local function send(ed)
    if S.compose == nil then
        return
    end
    -- One send at a time: a second C-c C-c while the program runs would
    -- send the mail twice.
    if S.sending then
        ed:notify("mail: sending…")
        return
    end
    local v = ed:panel_pane(S.compose, 1)
    local text = ed:text(v, 0, ed:len(v))
    local d, why = message.parse(text)
    if d == nil then
        ed:notify("mail: " .. why)
        return
    end
    if (d.headers.To or "") == "" and (d.headers.Cc or "") == "" then
        ed:notify("mail: no To")
        return
    end
    local raw = message.compose(d, S.extra, time.now())
    local b = backend(ed)
    if b == nil then
        return
    end
    S.sending = true
    -- This draft's: another may be open by the time the send ends.
    local sent_panel, extra = S.compose, S.extra
    ed:task(function(ed)
        local sent, ok, err = pcall(b.send, ed, opts(ed), raw)
        S.sending = false
        if not sent then
            error(ok, 0)
        end
        if not ok then
            ed:notify("mail: not sent: " .. tostring(err))
            return
        end
        if S.compose == sent_panel and S.extra == extra then
            close_compose(ed)
            S.extra = {}
            reopen(ed)
        end
        ed:toast("mail: sent to " .. (d.headers.To ~= "" and d.headers.To or d.headers.Cc))
        -- A reply marks what it answered.
        if extra["In-Reply-To"] and extra["In-Reply-To"] ~= "" then
            local id = string.match(extra["In-Reply-To"], "^<(.*)>$")
            if id then
                b.tag(ed, opts(ed), { "id:" .. id }, { "replied" }, {})
            end
        end
    end)
end

-- ---- Tags ----

-- Changes the selected thread's tags, then shows the list again.
local function retag(ed, add, remove, drop)
    local t, line = selected(ed)
    if t == nil then
        return
    end
    local b = backend(ed)
    if b == nil then
        return
    end
    ed:task(function(ed)
        local ok, why = b.tag(ed, opts(ed), { "thread:" .. t.id }, add, remove)
        if not ok then
            ed:notify("mail: " .. tostring(why))
            return
        end
        search(ed, S.query, drop and line or line)
    end)
end

local function has(t, tag)
    for _, x in ipairs(t.tags) do
        if x == tag then
            return true
        end
    end
    return false
end

local actions = {}

function actions.read(ed)
    local t = selected(ed)
    if t == nil then
        return
    end
    if t.unread then
        retag(ed, {}, { "unread" })
    end
    if alive(ed) then
        ed:panel_focus(S.panel, 2)
    end
end
function actions.search(ed)
    ed:task(function(ed)
        local q = ed:input("search: ", S.query or ed:get("mail-query"))
        if q and q ~= "" then
            search(ed, q, 1)
        end
    end)
end
function actions.compose(ed)
    new_draft(ed)
end
function actions.reply(ed)
    reply(ed, false)
end
function actions.reply_all(ed)
    reply(ed, true)
end
function actions.archive(ed)
    retag(ed, {}, { "inbox", "unread" }, true)
end
function actions.unread(ed)
    local t = selected(ed)
    if t then
        if t.unread then
            retag(ed, {}, { "unread" })
        else
            retag(ed, { "unread" }, {})
        end
    end
end
function actions.flag(ed)
    local t = selected(ed)
    if t then
        if has(t, "flagged") then
            retag(ed, {}, { "flagged" })
        else
            retag(ed, { "flagged" }, {})
        end
    end
end
function actions.delete(ed)
    retag(ed, { "deleted" }, { "inbox", "unread" }, true)
end
function actions.refresh(ed)
    local _, line = selected(ed)
    ed:task(function(ed)
        search(ed, S.query, line)
    end)
end
function actions.close(ed)
    close_panel(ed)
end
function actions.send(ed)
    send(ed)
end
function actions.abandon(ed)
    close_compose(ed)
    S.extra = {}
    reopen(ed)
end

ed:command("mail", "Toggle the mail float (space i)", function(ed, arg)
    if alive(ed) then
        close_panel(ed)
        return
    end
    open_panel(ed)
    local q = (arg and arg ~= "") and arg or ed:get("mail-query")
    ed:task(function(ed)
        search(ed, q, 1)
    end)
end)

ed:command("mail-compose", "Write a new mail (space I)", function(ed)
    new_draft(ed)
end)

ed:command("mail-do", "A mail key's action (bound in its panes)", function(ed, arg)
    local f = actions[arg or ""]
    if f then
        f(ed)
    end
end)

local list_keys = {
    ret = "mail-do read",
    s = "mail-do search",
    c = "mail-do compose",
    r = "mail-do reply",
    R = "mail-do reply_all",
    a = "mail-do archive",
    u = "mail-do unread",
    f = "mail-do flag",
    d = "mail-do delete",
    g = "mail-do refresh",
    q = "mail-do close",
}
ed:bind_local(S.list, "normal", list_keys)
ed:bind_local(S.view, "normal", {
    r = "mail-do reply",
    R = "mail-do reply_all",
    q = "mail-do close",
})
ed:bind_local(S.draft, "normal", {
    ["C-c C-c"] = "mail-do send",
    ["C-c C-k"] = "mail-do abandon",
})
ed:bind_local(S.draft, "insert", {
    ["C-c C-c"] = "mail-do send",
})

ed:on("selection", { buffer = S.list }, function(ed)
    if alive(ed) then
        show_soon(ed)
    end
end)

-- Other plugins may search and send.
ed:provide("mail", {
    compose = function(ed, to, subject, body)
        compose(ed, message.draft({ From = ed:get("mail-from"), To = to or "", Cc = "", Subject = subject or "" }, body or "\n"))
        return true
    end,
})
