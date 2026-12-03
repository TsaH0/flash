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
        or (string.sub(text, 1, #M.SEPARATOR + 1) == M.SEPARATOR .. "\n" and 0)
    if sep == nil then
        local at_end = string.find(text, "\n" .. M.SEPARATOR, 1, true)
        if at_end and at_end + #M.SEPARATOR == #text then
            sep = at_end
        else
            return nil, "no '" .. M.SEPARATOR .. "' line"
        end
    end
    local head = string.sub(text, 1, sep - 1)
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

-- `s` with non-ASCII as an RFC 2047 encoded word (UTF-8, base64), else as
-- it is.
local B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
function M.base64(s)
    local out = {}
    for i = 1, #s, 3 do
        local a, b, c = string.byte(s, i, i + 2)
        local n = a * 65536 + (b or 0) * 256 + (c or 0)
        local chars = {}
        for k = 3, 0, -1 do
            local idx = (n // (64 ^ k)) % 64
            chars[#chars + 1] = string.sub(B64, idx + 1, idx + 1)
        end
        if c == nil then
            chars[4] = "="
        end
        if b == nil then
            chars[3] = "="
        end
        out[#out + 1] = table.concat(chars)
    end
    return table.concat(out)
end

local function encode_word(s)
    if not string.find(s, "[\128-\255]") then
        return s
    end
    return "=?UTF-8?B?" .. M.base64(s) .. "?="
end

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
            host or "flash.localhost")
        lines[#lines + 1] = "Message-ID: " .. id
    end
    lines[#lines + 1] = "MIME-Version: 1.0"
    lines[#lines + 1] = "Content-Type: text/plain; charset=utf-8"
    lines[#lines + 1] = "Content-Transfer-Encoding: 8bit"
    local body = string.gsub(d.body or "", "\r?\n", "\r\n")
    return table.concat(lines, "\r\n") .. "\r\n\r\n" .. body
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
