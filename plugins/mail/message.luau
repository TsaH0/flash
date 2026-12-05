-- Mail messages for the mail plugin, without the editor: a compose
-- buffer's text parsed and turned into an RFC 5322 message, a reply's
-- draft, and a thread rendered for reading.

local M = {}

M.SEPARATOR = "--text follows this line--"

-- The headers a draft shows, in order.
M.HEADERS = { "From", "To", "Cc", "Subject" }

-- A draft's text: `headers` ({name = value}) above the separator, `body`
-- below.
function M.draft(headers, body)
    local lines = {}
    for _, name in ipairs(M.HEADERS) do
        lines[#lines + 1] = name .. ": " .. (headers[name] or "")
    end
    for name, value in pairs(headers) do
        local shown = false
        for _, h in ipairs(M.HEADERS) do
            if h == name then
                shown = true
            end
        end
        if not shown and name ~= "In-Reply-To" and name ~= "References" then
            lines[#lines + 1] = name .. ": " .. value
        end
    end
    lines[#lines + 1] = M.SEPARATOR
    return table.concat(lines, "\n") .. "\n" .. (body or "")
end

-- A draft parsed: headers ({name = value}, and their order), the body;
-- or nil and why.
function M.parse(text)
    local sep = string.find(text, "\n" .. M.SEPARATOR .. "\n", 1, true)
    if sep == nil and string.sub(text, 1, #M.SEPARATOR + 1) == M.SEPARATOR .. "\n" then
        sep = 0
    end
    if sep == nil then
        local at_end = string.find(text, "\n" .. M.SEPARATOR, 1, true)
        if at_end and at_end + #M.SEPARATOR == #text then
            sep = at_end
        else
            return nil, "no '" .. M.SEPARATOR .. "' line"
        end
    end
    -- A draft that starts with the separator has no headers.
    local head = sep > 0 and string.sub(text, 1, sep - 1) or ""
    local body = string.sub(text, sep + #M.SEPARATOR + 2)
    local headers, order = {}, {}
    local last = nil
    for line in string.gmatch(head .. "\n", "([^\n]*)\n") do
        local name, value = string.match(line, "^([%w%-]+):%s*(.*)$")
        if name then
            headers[name] = value
            order[#order + 1] = name
            last = name
        elseif last and string.match(line, "^%s+%S") then
            headers[last] = headers[last] .. " " .. (string.gsub(line, "^%s+", ""))
        end
    end
    return { headers = headers, order = order, body = body }
end

-- `s` with non-ASCII as RFC 2047 encoded words (UTF-8, base64), else as
-- it is. Each word holds at most 45 bytes of whole characters, so it
-- stays within 75 characters; words are folded onto lines of their own
-- (the whitespace between encoded words is not part of the text).
local function encode_word(s)
    if not string.find(s, "[\128-\255]") then
        return s
    end
    local words = {}
    local from = 1
    while from <= #s do
        local to = math.min(from + 44, #s)
        -- Back up to the end of a whole character.
        while to < #s and to > from do
            local next_byte = string.byte(s, to + 1)
            if next_byte < 0x80 or next_byte >= 0xC0 then
                break
            end
            to -= 1
        end
        words[#words + 1] = "=?UTF-8?B?" .. base64.encode(string.sub(s, from, to)) .. "?="
        from = to + 1
    end
    return table.concat(words, "\r\n ")
end

-- An address list's parts: split at commas outside quotes and <>.
local function address_parts(value)
    local parts, start, quoted, angle = {}, 1, false, false
    for i = 1, #value do
        local c = string.sub(value, i, i)
        if c == '"' and string.sub(value, i - 1, i - 1) ~= "\\" then
            quoted = not quoted
        elseif c == "<" and not quoted then
            angle = true
        elseif c == ">" and not quoted then
            angle = false
        elseif c == "," and not quoted and not angle then
            parts[#parts + 1] = string.sub(value, start, i - 1)
            start = i + 1
        end
    end
    parts[#parts + 1] = string.sub(value, start)
    return parts
end

-- An address header's value with each non-ASCII display name encoded
-- ("José <j@x>" -> "=?UTF-8?B?...?= <j@x>"); addresses stay as they are.
local function encode_addresses(value)
    local out = {}
    for _, part in ipairs(address_parts(value)) do
        local name, addr = string.match(part, "^%s*(.-)%s*(<[^>]*>)%s*$")
        if name and string.find(name, "[\128-\255]") then
            local bare = string.match(name, '^"(.*)"$')
            if bare then
                name = string.gsub(bare, '\\(.)', "%1")
            end
            part = encode_word(name) .. " " .. addr
        else
            part = string.match(part, "^%s*(.-)%s*$")
        end
        if part ~= "" then
            out[#out + 1] = part
        end
    end
    return table.concat(out, ", ")
end

M.ADDRESS_HEADERS = { from = true, to = true, cc = true, bcc = true, ["reply-to"] = true }

-- The message to send for draft `d` (from `parse`): headers in order,
-- then Date, Message-ID, MIME; `extra` ({name = value}) adds headers the
-- draft does not show (In-Reply-To, References). CRLF line ends.
function M.compose(d, extra, now, host)
    local lines = {}
    local seen = {}
    for _, name in ipairs(d.order) do
        local value = d.headers[name]
        if value ~= nil and value ~= "" and not seen[string.lower(name)] then
            seen[string.lower(name)] = true
            if name == "Subject" then
                value = encode_word(value)
            elseif M.ADDRESS_HEADERS[string.lower(name)] then
                value = encode_addresses(value)
            end
            lines[#lines + 1] = name .. ": " .. value
        end
    end
    for name, value in pairs(extra or {}) do
        if value ~= "" and not seen[string.lower(name)] then
            seen[string.lower(name)] = true
            lines[#lines + 1] = name .. ": " .. value
        end
    end
    if not seen["date"] then
        lines[#lines + 1] = "Date: " .. time.date("%a, %d %b %Y %H:%M:%S %z", now)
    end
    if not seen["message-id"] then
        local id = string.format("<%s.%s@%s>", time.date("%Y%m%d%H%M%S", now, { utc = true }),
            string.sub(hash.sha256(tostring(now) .. (d.headers.Subject or "") .. (d.body or "")), 1, 12),
            host or "dragon.localhost")
        lines[#lines + 1] = "Message-ID: " .. id
    end
    lines[#lines + 1] = "MIME-Version: 1.0"
    lines[#lines + 1] = "Content-Type: text/plain; charset=utf-8"
    lines[#lines + 1] = "Content-Transfer-Encoding: 8bit"
    local body = string.gsub(d.body or "", "\r?\n", "\r\n")
    return table.concat(lines, "\r\n") .. "\r\n\r\n" .. body
end

-- `s` in `n` columns: padded with spaces, or cut to n - 1 whole
-- characters and an ellipsis.
function M.pad(s, n)
    local w = utf8.len(s) or #s
    if w > n then
        local cut = utf8.offset(s, n) or n
        return string.sub(s, 1, cut - 1) .. "…"
    end
    return s .. string.rep(" ", n - w)
end

-- The addresses of a header value, without names: "a@x, B <b@y>" ->
-- {"a@x", "b@y"}.
function M.addresses(value)
    local out = {}
    for part in string.gmatch((value or "") .. ",", "([^,]*),") do
        local addr = string.match(part, "<([^>]+)>") or string.match(part, "([^%s<>]+@[^%s<>]+)")
        if addr then
            out[#out + 1] = addr
        end
    end
    return out
end

-- The draft replying to message `m` ({headers, body, id}), from `me`;
-- `all` replies to the others too. Returns the draft's text and the
-- extra headers (In-Reply-To, References).
function M.reply(m, me, all)
    local h = m.headers or {}
    local to = h["Reply-To"] ~= nil and h["Reply-To"] ~= "" and h["Reply-To"] or h.From or ""
    local cc = ""
    if all then
        local mine = {}
        for _, a in ipairs(M.addresses(me)) do
            mine[string.lower(a)] = true
        end
        for _, a in ipairs(M.addresses(to)) do
            mine[string.lower(a)] = true
        end
        local others = {}
        for _, a in ipairs(M.addresses((h.To or "") .. "," .. (h.Cc or ""))) do
            if not mine[string.lower(a)] then
                others[#others + 1] = a
                mine[string.lower(a)] = true
            end
        end
        cc = table.concat(others, ", ")
    end
    local subject = h.Subject or ""
    if not string.match(string.lower(subject), "^re:") then
        subject = "Re: " .. subject
    end
    local quoted = {}
    quoted[1] = "On " .. (h.Date or "?") .. ", " .. (h.From or "?") .. " wrote:"
    for line in string.gmatch((m.body or "") .. "\n", "([^\n]*)\n") do
        quoted[#quoted + 1] = (line == "" and ">" or ("> " .. line))
    end
    while quoted[#quoted] == ">" do
        quoted[#quoted] = nil
    end
    local text = M.draft({ From = me, To = to, Cc = cc, Subject = subject }, "\n\n" .. table.concat(quoted, "\n") .. "\n")
    local id = m.id and ("<" .. m.id .. ">") or ""
    local refs = h.References and h.References ~= "" and (h.References .. " " .. id) or id
    return text, { ["In-Reply-To"] = id, References = refs }
end

-- A thread ({messages}) as text to read; each message's header lines'
-- offsets come back for styling: {text, headers = {{start, end}}}.
function M.render(messages)
    local out = {}
    local len = 0
    local headers = {}
    local function emit(s, is_header)
        if is_header then
            headers[#headers + 1] = { len, len + #s }
        end
        out[#out + 1] = s
        len += #s + 1
    end
    for i, m in ipairs(messages) do
        if i > 1 then
            emit(string.rep("─", 60))
        end
        local h = m.headers or {}
        for _, name in ipairs({ "From", "To", "Cc", "Date", "Subject" }) do
            if h[name] and h[name] ~= "" then
                emit(name .. ": " .. h[name], true)
            end
        end
        if m.tags and #m.tags > 0 then
            emit("Tags: " .. table.concat(m.tags, " "), true)
        end
        emit("")
        for line in string.gmatch((m.body or "") .. "\n", "([^\n]*)\n") do
            emit((string.gsub(line, "\r$", "")))
        end
        for _, a in ipairs(m.attachments or {}) do
            emit("[attachment: " .. a .. "]")
        end
    end
    while #out > 0 and out[#out] == "" do
        out[#out] = nil
    end
    return { text = table.concat(out, "\n"), headers = headers }
end

return M
