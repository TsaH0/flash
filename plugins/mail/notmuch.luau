-- The mail plugin's notmuch backend: notmuch's JSON (`search
-- --format=json`, `show --format=json`) read into plain tables, tags
-- changed with `notmuch tag`, mail sent through a sendmail-compatible
-- program (`sendmail -t -i`, `msmtp -t -i`). Every call runs a program, so
-- each is in a task. Another backend is a module with the same functions.

local M = {}

local function run(ed, cmd, stdin, cwd)
    local r, why = ed:run({ cmd = cmd, cwd = cwd, stdin = stdin, max_output = 32 * 1024 * 1024, timeout_ms = 60000 })
    if r == nil then
        return nil, why
    end
    if r.code ~= 0 then
        local err = r.stderr ~= "" and r.stderr or r.stdout
        return nil, (string.gsub(err, "%s+$", ""))
    end
    return r.stdout
end

local function prog(o)
    return o.program or "notmuch"
end

-- Threads matching `query`, newest first: {{id, date, authors, subject,
-- tags, matched, total, unread}}.
function M.search(ed, o, query, limit)
    local out, why = run(ed, {
        prog(o),
        "search",
        "--format=json",
        "--output=summary",
        "--sort=newest-first",
        "--limit=" .. tostring(limit or 200),
        query,
    }, nil, o.cwd)
    if out == nil then
        return nil, why
    end
    local ok, list = pcall(json.decode, out)
    if not ok or type(list) ~= "table" then
        return nil, "notmuch search: not JSON"
    end
    local threads = {}
    for _, t in ipairs(list) do
        local tags = type(t.tags) == "table" and t.tags or {}
        local unread = false
        for _, tag in ipairs(tags) do
            if tag == "unread" then
                unread = true
            end
        end
        threads[#threads + 1] = {
            id = t.thread,
            date = t.date_relative or "",
            timestamp = t.timestamp,
            authors = type(t.authors) == "string" and t.authors or "",
            subject = type(t.subject) == "string" and t.subject or "",
            tags = tags,
            matched = t.matched,
            total = t.total,
            unread = unread,
        }
    end
    return threads
end

-- The text of a MIME part tree: text/plain parts, else text/html with its
-- tags taken out; attachments' names.
local function strip_html(html)
    local t = string.gsub(html, "<[Ss][Tt][Yy][Ll][Ee].-</[Ss][Tt][Yy][Ll][Ee]>", "")
    t = string.gsub(t, "<[Bb][Rr]%s*/?>", "\n")
    t = string.gsub(t, "</[Pp]>", "\n\n")
    t = string.gsub(t, "<[^>]+>", "")
    t = string.gsub(t, "&nbsp;", " ")
    t = string.gsub(t, "&lt;", "<")
    t = string.gsub(t, "&gt;", ">")
    t = string.gsub(t, "&quot;", '"')
    t = string.gsub(t, "&amp;", "&")
    t = string.gsub(t, "\n\n\n+", "\n\n")
    return t
end

local function walk(part, out)
    if type(part) ~= "table" then
        return
    end
    local ctype = string.lower(tostring(part["content-type"] or ""))
    local disposition = part["content-disposition"]
    if part.filename and disposition == "attachment" then
        out.attachments[#out.attachments + 1] = tostring(part.filename) .. " (" .. ctype .. ")"
        return
    end
    if type(part.content) == "table" then
        for _, sub in ipairs(part.content) do
            walk(sub, out)
        end
    elseif type(part.content) == "string" then
        if ctype == "text/plain" then
            out.plain[#out.plain + 1] = part.content
        elseif ctype == "text/html" then
            out.html[#out.html + 1] = part.content
        end
    elseif part.filename then
        out.attachments[#out.attachments + 1] = tostring(part.filename) .. " (" .. ctype .. ")"
    end
end

-- notmuch's thread structure ([[message, [replies]], ...]) flattened in
-- order.
local function flatten(node, out)
    if type(node) ~= "table" then
        return
    end
    if node.id and node.headers then
        out[#out + 1] = node
        return
    end
    for _, child in ipairs(node) do
        flatten(child, out)
    end
end

-- The messages of thread `id`, in thread order: {{id, headers, tags,
-- body, attachments}}.
function M.show(ed, o, id)
    local out, why = run(ed, {
        prog(o),
        "show",
        "--format=json",
        "--entire-thread=true",
        "--include-html",
        "thread:" .. id,
    }, nil, o.cwd)
    if out == nil then
        return nil, why
    end
    local ok, tree = pcall(json.decode, out)
    if not ok or type(tree) ~= "table" then
        return nil, "notmuch show: not JSON"
    end
    local raw = {}
    flatten(tree, raw)
    local messages = {}
    for _, m in ipairs(raw) do
        local parts = { plain = {}, html = {}, attachments = {} }
        for _, b in ipairs(type(m.body) == "table" and m.body or {}) do
            walk(b, parts)
        end
        local body
        if #parts.plain > 0 then
            body = table.concat(parts.plain, "\n")
        elseif #parts.html > 0 then
            body = strip_html(table.concat(parts.html, "\n"))
        else
            body = ""
        end
        messages[#messages + 1] = {
            id = m.id,
            headers = type(m.headers) == "table" and m.headers or {},
            tags = type(m.tags) == "table" and m.tags or {},
            body = body,
            attachments = parts.attachments,
        }
    end
    return messages
end

-- Adds and removes tags on messages or threads (`ids` are notmuch terms:
-- id:..., thread:...).
function M.tag(ed, o, terms, add, remove)
    local cmd = { prog(o), "tag" }
    for _, t in ipairs(add or {}) do
        cmd[#cmd + 1] = "+" .. t
    end
    for _, t in ipairs(remove or {}) do
        cmd[#cmd + 1] = "-" .. t
    end
    cmd[#cmd + 1] = "--"
    for i, term in ipairs(terms) do
        if i > 1 then
            cmd[#cmd + 1] = "or"
        end
        cmd[#cmd + 1] = term
    end
    local out, why = run(ed, cmd, nil, o.cwd)
    return out ~= nil, why
end

-- Sends `message` (RFC 5322 text) through the send program. `-i`: a line
-- holding only "." is text, not the end of the message.
function M.send(ed, o, message)
    local cmd = { o.send or "sendmail" }
    for _, a in ipairs(o.send_args or { "-t", "-i" }) do
        cmd[#cmd + 1] = a
    end
    local out, why = run(ed, cmd, message, o.cwd)
    return out ~= nil, why
end

return M
