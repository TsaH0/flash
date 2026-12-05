-- The agent backends' wire protocols, without the editor: each turns the
-- lines a backend prints into normalized events, and a prompt into the
-- line it reads. The UI (init.luau) and other plugins see only these:
--
--   {kind = "init", model?, session?}
--   {kind = "text", text}              a piece of the assistant's reply
--   {kind = "thinking", text}
--   {kind = "tool", id, name, input, path?}   a tool call; `path` for a
--                                      file-editing tool (Edit, Write, ...)
--   {kind = "tool_result", id, error, text}
--   {kind = "done", cost?, turns?, error?}    the turn is over
--   {kind = "error", text}
--
-- A third-party backend (another plugin) emits the same tables; see the
-- reference's "agent" section.

local M = {}

-- ---- Lines from chunks ----

-- A splitter: feed it chunks, get back the complete lines (LF-split, a
-- trailing CR dropped). The rest waits for the next chunk.
function M.lines()
    local rest = ""
    return function(chunk)
        local text = rest .. chunk
        local out = {}
        local from = 1
        while true do
            local nl = string.find(text, "\n", from, true)
            if nl == nil then
                break
            end
            local line = string.sub(text, from, nl - 1)
            if string.sub(line, -1) == "\r" then
                line = string.sub(line, 1, -2)
            end
            if line ~= "" then
                out[#out + 1] = line
            end
            from = nl + 1
        end
        rest = string.sub(text, from)
        return out
    end
end

local function decode(line)
    local ok, v = pcall(json.decode, line)
    if ok and type(v) == "table" then
        return v
    end
    return nil
end

-- The text of a tool result's content: a string, or a list of blocks.
local function result_text(content)
    if type(content) == "string" then
        return content
    end
    if type(content) ~= "table" then
        return ""
    end
    local parts = {}
    for _, block in ipairs(content) do
        if type(block) == "table" and type(block.text) == "string" then
            parts[#parts + 1] = block.text
        end
    end
    return table.concat(parts, "\n")
end

-- ---- Claude Code: `claude -p --input-format stream-json
-- --output-format stream-json --verbose --include-partial-messages` ----

M.claude = {}

-- The tools that change a file, and the input field naming it.
M.claude.FILE_TOOLS = {
    Edit = "file_path",
    MultiEdit = "file_path",
    Write = "file_path",
    NotebookEdit = "notebook_path",
}

-- The command line, from options {program?, model?, permission_mode?,
-- allowed_tools? (list), extra? (list)}.
function M.claude.command(o)
    local cmd = {
        o.program or "claude",
        "-p",
        "--input-format",
        "stream-json",
        "--output-format",
        "stream-json",
        "--verbose",
        "--include-partial-messages",
    }
    if o.permission_mode and o.permission_mode ~= "" then
        cmd[#cmd + 1] = "--permission-mode"
        cmd[#cmd + 1] = o.permission_mode
    end
    if o.model and o.model ~= "" then
        cmd[#cmd + 1] = "--model"
        cmd[#cmd + 1] = o.model
    end
    if o.allowed_tools and #o.allowed_tools > 0 then
        cmd[#cmd + 1] = "--allowedTools"
        for _, t in ipairs(o.allowed_tools) do
            cmd[#cmd + 1] = t
        end
    end
    for _, a in ipairs(o.extra or {}) do
        cmd[#cmd + 1] = a
    end
    return cmd
end

-- The stdin line for a user prompt.
function M.claude.prompt(text)
    return json.encode({ type = "user", message = { role = "user", content = text } }) .. "\n"
end

-- A decoder: feed it one line, get back a list of events. It remembers
-- which messages streamed their text, so the final message does not
-- repeat it.
function M.claude.decoder()
    local streamed = {}
    local current = nil
    return function(line)
        local v = decode(line)
        if v == nil then
            return {}
        end
        local out = {}
        local t = v.type
        if t == "system" and v.subtype == "init" then
            out[1] = { kind = "init", model = v.model, session = v.session_id }
        elseif t == "stream_event" and type(v.event) == "table" then
            local e = v.event
            if e.type == "message_start" and type(e.message) == "table" then
                current = e.message.id
            elseif e.type == "content_block_delta" and type(e.delta) == "table" then
                if e.delta.type == "text_delta" and type(e.delta.text) == "string" then
                    if current then
                        streamed[current] = true
                    end
                    out[1] = { kind = "text", text = e.delta.text }
                elseif e.delta.type == "thinking_delta" and type(e.delta.thinking) == "string" then
                    out[1] = { kind = "thinking", text = e.delta.thinking }
                end
            end
        elseif t == "assistant" and type(v.message) == "table" then
            local seen = v.message.id and streamed[v.message.id]
            for _, block in ipairs(v.message.content or {}) do
                if block.type == "text" and not seen and type(block.text) == "string" then
                    out[#out + 1] = { kind = "text", text = block.text }
                elseif block.type == "tool_use" then
                    local input = type(block.input) == "table" and block.input or {}
                    local field = M.claude.FILE_TOOLS[block.name]
                    out[#out + 1] = {
                        kind = "tool",
                        id = block.id,
                        name = block.name,
                        input = input,
                        path = field and input[field] or nil,
                    }
                end
            end
        elseif t == "user" and type(v.message) == "table" and type(v.message.content) == "table" then
            for _, block in ipairs(v.message.content) do
                if type(block) == "table" and block.type == "tool_result" then
                    out[#out + 1] = {
                        kind = "tool_result",
                        id = block.tool_use_id,
                        error = block.is_error == true,
                        text = result_text(block.content),
                    }
                end
            end
        elseif t == "result" then
            local failed = v.is_error == true or (v.subtype ~= nil and v.subtype ~= "success")
            out[1] = {
                kind = "done",
                cost = tonumber(v.total_cost_usd),
                turns = tonumber(v.num_turns),
                error = failed and (type(v.result) == "string" and v.result or v.subtype) or nil,
            }
        end
        return out
    end
end

-- ---- pi: `pi --mode rpc --no-session` ----

M.pi = {}

M.pi.FILE_TOOLS = { edit = "path", write = "path" }

function M.pi.command(o)
    local cmd = { o.program or "pi", "--mode", "rpc", "--no-session" }
    if o.model and o.model ~= "" then
        cmd[#cmd + 1] = "--model"
        cmd[#cmd + 1] = o.model
    end
    for _, a in ipairs(o.extra or {}) do
        cmd[#cmd + 1] = a
    end
    return cmd
end

local next_id = 0

function M.pi.prompt(text)
    next_id += 1
    return json.encode({ id = "dragon-" .. next_id, type = "prompt", message = text }) .. "\n"
end

function M.pi.abort()
    return json.encode({ type = "abort" }) .. "\n"
end

function M.pi.decoder()
    local cost = 0
    local last = 0
    return function(line)
        local v = decode(line)
        if v == nil then
            return {}
        end
        local t = v.type
        if t == "response" then
            if v.success == false then
                return { { kind = "error", text = tostring(v.error or v.command) } }
            end
            return {}
        elseif t == "session" then
            return { { kind = "init", session = v.id } }
        elseif t == "message_update" and type(v.assistantMessageEvent) == "table" then
            local e = v.assistantMessageEvent
            if type(v.usage) == "table" and type(v.usage.cost) == "table" then
                last = tonumber(v.usage.cost.total) or last
            end
            if e.type == "text_delta" and type(e.delta) == "string" then
                return { { kind = "text", text = e.delta } }
            elseif e.type == "thinking_delta" and type(e.delta) == "string" then
                return { { kind = "thinking", text = e.delta } }
            end
        elseif t == "message_end" then
            -- The usage of an assistant message counts once, at its end.
            cost += last
            last = 0
        elseif t == "tool_execution_start" then
            local args = type(v.args) == "table" and v.args or {}
            local field = M.pi.FILE_TOOLS[v.toolName]
            return {
                {
                    kind = "tool",
                    id = v.toolCallId,
                    name = v.toolName,
                    input = args,
                    path = field and args[field] or nil,
                },
            }
        elseif t == "tool_execution_end" then
            local result = type(v.result) == "table" and v.result or {}
            return {
                {
                    kind = "tool_result",
                    id = v.toolCallId,
                    error = v.isError == true,
                    text = result_text(result.content),
                },
            }
        elseif t == "agent_settled" then
            local spent = cost
            cost = 0
            return {
                {
                    kind = "done",
                    cost = spent > 0 and spent or nil,
                    error = v.aborted and "aborted" or nil,
                },
            }
        end
        return {}
    end
end

-- A one-line summary of a tool call, for the transcript; a path under
-- `base` is shown relative to it.
function M.summary(e, base)
    local input = e.input or {}
    local what = e.path
        or input.command
        or input.pattern
        or input.file_path
        or input.path
        or input.url
        or input.query
        or input.description
        or ""
    what = string.gsub(tostring(what), "%s+", " ")
    if base and string.sub(what, 1, #base + 1) == base .. "/" then
        what = string.sub(what, #base + 2)
    end
    if #what > 80 then
        what = string.sub(what, 1, 77) .. "..."
    end
    return tostring(e.name) .. (what ~= "" and (" " .. what) or "")
end

return M
