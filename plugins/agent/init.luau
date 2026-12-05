-- agent (Stage 14): a coding-agent harness on `space a`, in the spirit of
-- Emacs's gptel and agent-shell. A dock on the right holds the
-- conversation; `i` asks, the agent's reply streams in, its tool calls
-- show as one line each, and the files it edits are announced to other
-- plugins (`agent:edited`, `agent:done`) and reloaded when the turn ends.
--
-- Backends:
-- - `claude` (Claude Code): one long-lived `claude -p` speaking
--   stream-json; a stop kills it and the next prompt resumes the session.
-- - `pi`: `pi --mode rpc`; a stop sends `abort`.
-- - any other name: a plugin providing the service
--   `agent.backend.<name>` ({start, send, stop}) and emitting
--   `<its name>:agent-event` events in protocol.luau's shape. A `stop`
--   that returns true ends the turn later with a `done`; the next prompt
--   waits for it (at most 10 s).
--
-- It needs `run:<program>` and a read grant for where it runs (Dragon's
-- start directory): `[plugins.agent] allow = ["run:claude", "fs.read:."]`.

local ed = ...
local proto = require("./protocol")

ed:option({
    name = "agent-backend",
    doc = "The agent backend: claude, pi, or the name of a plugin's agent.backend service.",
    kind = "string",
    default = "claude",
    max_len = 64,
})
ed:option({
    name = "agent-program",
    doc = "The backend's program (empty: its usual name, claude or pi).",
    kind = "string",
    default = "",
    max_len = 1024,
})
ed:option({
    name = "agent-model",
    doc = "The model to ask for (empty: the backend's default).",
    kind = "string",
    default = "",
    max_len = 128,
})
ed:option({
    name = "agent-permission-mode",
    doc = "Claude Code's permission mode: acceptEdits lets it edit files; plan only plans.",
    kind = "choice",
    choices = { "acceptEdits", "default", "plan", "bypassPermissions" },
    default = "acceptEdits",
})

-- How long a stopped pi or plugin backend has to end its turn.
local ABORT_WAIT_MS = 10000

local S = {
    log = ed:buffer({ name = "agent://chat", text = "", read_only = true }),
    panel = nil,
    job = nil,
    backend = nil,
    split = nil,
    decode = nil,
    busy = false,
    queue = {},
    -- backend name -> its session id.
    sessions = {},
    model = nil,
    -- What the transcript ends with: "text", "tool" or nil (a line start).
    tail = nil,
    -- Styled ranges not yet marked (no view showed the log): {scope, a, b}.
    unmarked = {},
    -- Files edited: path -> edits, all session; and this turn's.
    edited = {},
    turn = {},
    cost = 0,
    stderr = "",
}

local function alive(ed)
    return S.panel ~= nil and (pcall(ed.panel_pane, ed, S.panel, 1))
end

local function pane(ed)
    return alive(ed) and ed:panel_pane(S.panel, 1) or nil
end

-- Marks the styled ranges waiting, once a view shows the log.
local function flush_marks(ed)
    local v = pane(ed)
    if v == nil or #S.unmarked == 0 then
        return
    end
    local by = {}
    for _, m in ipairs(S.unmarked) do
        by[m[1]] = by[m[1]] or {}
        local list = by[m[1]]
        list[#list + 1] = m[2]
        list[#list + 1] = m[3]
    end
    for scope, list in pairs(by) do
        pcall(ed.mark, ed, v, list, scope)
    end
    S.unmarked = {}
end

-- Appends `text` (drawn in `scope` if given); follows the end if the
-- cursor was there.
local function put(ed, text, scope)
    if text == "" then
        return
    end
    local v = pane(ed)
    local follow = false
    local before = 0
    if v ~= nil then
        before = ed:len(v)
        local r = ed:ranges(v)
        follow = r[2] >= before - 1
    else
        -- The log's length without a view: kept by counting.
        before = S.length or 0
    end
    local after = ed:append(S.log, text)
    S.length = after
    if scope then
        S.unmarked[#S.unmarked + 1] = { scope, before, after }
    end
    if string.sub(text, -1) == "\n" then
        S.tail = nil
    end
    flush_marks(ed)
    if v ~= nil and follow then
        -- On the last character (its start: a reply may end in "…").
        local at = ed:move_graphemes(v, after, -1)
        pcall(ed.set_ranges, ed, v, { at, at })
    end
end

local function line_start(ed)
    if S.tail ~= nil then
        put(ed, "\n")
        S.tail = nil
    end
end

local function absolute(p)
    if type(p) ~= "string" or p == "" then
        return nil
    end
    if string.sub(p, 1, 1) == "/" then
        return p
    end
    return path.join(path.start(), p)
end

local function set_busy(ed, busy)
    S.busy = busy
    ed:refresh_segments()
end

-- ---- Events from the backend ----

local function on_event(ed, e)
    if e.kind == "init" then
        if e.session then
            -- A session belongs to its backend: Claude Code resumes only
            -- its own.
            -- Each backend's own: a turn on another does not lose it.
            S.sessions[S.backend or ""] = e.session
        end
        S.model = e.model or S.model
    elseif e.kind == "text" then
        if S.tail ~= "text" then
            line_start(ed)
        end
        put(ed, e.text)
        S.tail = string.sub(e.text, -1) == "\n" and nil or "text"
    elseif e.kind == "thinking" then
        -- Not shown: the reply is what matters; a toast says it thinks.
        S.think = ed:toast("agent: thinking…", { ms = 1500, id = S.think })
    elseif e.kind == "tool" then
        line_start(ed)
        put(ed, "  ▸ " .. proto.summary(e, path.start()) .. "\n", "ui.virtual-text")
        local p = absolute(e.path)
        if p then
            S.edited[p] = (S.edited[p] or 0) + 1
            S.turn[p] = true
            ed:emit("edited", { path = p, tool = tostring(e.name) })
        end
    elseif e.kind == "tool_result" then
        if e.error then
            local first = string.match(e.text or "", "^[^\n]*") or ""
            if #first > 120 then
                first = string.sub(first, 1, 117) .. "..."
            end
            line_start(ed)
            put(ed, "    ✗ " .. first .. "\n", "ui.sign.error")
        end
    elseif e.kind == "error" then
        line_start(ed)
        put(ed, "  ! " .. tostring(e.text) .. "\n", "ui.sign.error")
    elseif e.kind == "done" then
        if (S.stale or 0) > 0 then
            -- A turn stopped earlier, ended late: not this turn's end.
            S.stale -= 1
            return
        end
        S.aborting = false
        S.sent, S.resent = nil, false
        line_start(ed)
        local bits = {}
        if e.turns then
            bits[#bits + 1] = e.turns .. (e.turns == 1 and " turn" or " turns")
        end
        if e.cost then
            S.cost += e.cost
            bits[#bits + 1] = string.format("$%.4f", e.cost)
        end
        if e.error then
            bits[#bits + 1] = "error: " .. tostring(e.error)
        end
        put(ed, "  — " .. (#bits > 0 and table.concat(bits, " · ") or "done") .. "\n\n", "ui.panel.footer")
        local files = {}
        for p in pairs(S.turn) do
            files[#files + 1] = p
        end
        table.sort(files)
        S.turn = {}
        set_busy(ed, false)
        -- Open, unmodified buffers of the edited files take their new text.
        local open = {}
        for _, v in ipairs(ed:views()) do
            local ok, p = pcall(ed.path, ed, v)
            if ok and p then
                open[p] = true
            end
        end
        for _, p in ipairs(files) do
            if open[p] then
                ed:run("reload", p)
            end
        end
        ed:emit("done", { files = files, cost = e.cost, error = e.error })
        if not alive(ed) then
            ed:toast("agent: done" .. (#files > 0 and (", " .. #files .. " files edited") or ""))
        end
        local nxt = table.remove(S.queue, 1)
        if nxt then
            S.send(ed, nxt)
        end
    end
end

-- ---- Backends ----

-- A backend Dragon runs itself (claude, pi): protocol.luau's tables with a
-- command, not its helper functions.
local function builtin(name)
    local kind = name and proto[name]
    return type(kind) == "table" and kind.command ~= nil
end

local function options(ed)
    local o = {
        program = ed:get("agent-program"),
        model = ed:get("agent-model"),
        permission_mode = ed:get("agent-permission-mode"),
    }
    if o.program == "" then
        o.program = nil
    end
    return o
end

-- Drops the backend's process: killed, its later output ignored.
local function drop_job()
    if S.job then
        pcall(S.job.kill, S.job)
        S.job = nil
    end
    S.gen = (S.gen or 0) + 1
    S.inbox = {}
    S.aborting = false
    S.sent = nil
    -- Its late `done`s go with it.
    S.stale = 0
end

local function exited(ed, code, signal, err)
    S.job = nil
    S.aborting = false
    S.stale = 0
    -- A prompt written as the process was ending (the turn before ended
    -- in an error, and the process with it): it never read it. Sent
    -- again, to a new process, once.
    local unread = S.sent
    if unread and not S.heard and not S.resent and err == nil then
        S.resent = true
        S.send(ed, unread)
        if S.job or not builtin(S.backend) then
            return
        end
        -- It could not start again (said so): the turn is over.
    end
    S.sent, S.resent = nil, false
    local was = S.busy
    set_busy(ed, false)
    line_start(ed)
    if err then
        put(ed, "  ! the agent did not start: " .. tostring(err) .. "\n", "ui.sign.error")
    elseif code ~= 0 or was then
        local why = signal and ("signal " .. tostring(signal)) or ("code " .. tostring(code))
        local tail = string.match(S.stderr, "([^\n]+)\n*$")
        put(ed, "  ! the agent stopped (" .. why .. ")" .. (tail and (": " .. tail) or "") .. "\n", "ui.sign.error")
    end
    S.stderr = ""
    -- What was asked meanwhile goes on, to a new process; not if the
    -- program cannot start (said so).
    if err then
        S.queue = {}
    elseif was then
        local nxt = table.remove(S.queue, 1)
        if nxt then
            S.send(ed, nxt)
        end
    end
end

S.inbox = {}
S.draining = false

-- Handles the queued output and exit, in order.
local function drain(ed)
    S.draining = false
    local inbox = S.inbox
    S.inbox = {}
    local gen = S.gen
    for _, item in ipairs(inbox) do
        -- An event in this batch started another process (the next
        -- queued prompt): the rest is the old one's, its exit included.
        if S.gen ~= gen then
            break
        end
        if type(item) == "string" then
            for _, line in ipairs(S.split(item)) do
                for _, e in ipairs(S.decode(line)) do
                    if S.gen ~= gen then
                        break
                    end
                    -- The process answered the prompt in flight (a `done`
                    -- may send the next, which waits for its own).
                    S.heard = true
                    on_event(ed, e)
                end
                if S.gen ~= gen then
                    break
                end
            end
        else
            exited(ed, item.code, item.signal, item.err)
        end
    end
end

function S.drain_soon(ed)
    if not S.draining then
        S.draining = true
        ed:after(0, drain)
    end
end

local function start(ed, name)
    local kind = proto[name]
    local o = options(ed)
    local cmd = kind.command(o)
    if name == "claude" and S.sessions.claude then
        cmd[#cmd + 1] = "--resume"
        cmd[#cmd + 1] = S.sessions.claude
    end
    S.split = proto.lines()
    S.decode = kind.decoder()
    -- A process replaced (stopped, a new session) may still print or exit:
    -- its generation is no longer the current one, so that is ignored.
    S.gen = (S.gen or 0) + 1
    local gen = S.gen
    -- Output callbacks run under the hook budget (1 ms): they only queue
    -- the chunk; a timer (the command budget) parses and draws it.
    local ok, job = pcall(ed.spawn, ed, {
        cmd = cmd,
        on_stdout = function(ed, chunk)
            if gen == S.gen then
                S.inbox[#S.inbox + 1] = chunk
                S.drain_soon(ed)
            end
        end,
        on_stderr = function(ed, chunk)
            if gen == S.gen then
                S.stderr = string.sub(S.stderr .. chunk, -2000)
            end
        end,
        on_exit = function(ed, code, signal, err)
            if gen == S.gen then
                S.inbox[#S.inbox + 1] = { code = code, signal = signal, err = err }
                S.drain_soon(ed)
            end
        end,
    })
    if not ok then
        return nil, tostring(job)
    end
    return job
end

-- Sends `text` to the backend, starting it if needed.
function S.send(ed, text)
    local name = ed:get("agent-backend")
    if builtin(name) then
        if S.job == nil or S.backend ~= name or not S.job:running() then
            drop_job()
            local job, why = start(ed, name)
            if job == nil then
                line_start(ed)
                put(ed, "  ! " .. why .. "\n", "ui.sign.error")
                return
            end
            S.job = job
            S.backend = name
        end
        S.job:write(proto[name].prompt(text))
        S.sent, S.heard = text, false
    else
        local svc = ed:service("agent.backend." .. name)
        if svc == nil then
            line_start(ed)
            put(ed, "  ! no agent backend " .. name .. " (claude, pi, or a plugin's agent.backend." .. name .. ")\n", "ui.sign.error")
            return
        end
        if S.backend ~= name then
            -- A process of the backend before would end this turn when
            -- it exits.
            drop_job()
            svc.start(ed, options(ed))
            S.backend = name
        end
        svc.send(ed, text)
    end
    set_busy(ed, true)
end

-- A backend plugin's events.
ed:on("plugin", function(ed, events)
    for _, e in ipairs(events) do
        if S.backend and not builtin(S.backend) and type(e.name) == "string" and string.match(e.name, ":agent%-event$") and type(e.data) == "table" then
            on_event(ed, e.data)
        end
    end
end)

-- ---- Asking ----

local function ask(ed, text)
    if text == nil or string.match(text, "^%s*$") then
        return
    end
    line_start(ed)
    put(ed, "▶ You  " .. time.date("%H:%M") .. "\n", "ui.panel.title")
    put(ed, text .. "\n\n")
    put(ed, "◆ " .. ed:get("agent-backend") .. "\n", "ui.panel.title")
    S.tail = nil
    if S.busy then
        S.queue[#S.queue + 1] = text
        put(ed, "  (queued)\n", "ui.panel.footer")
        return
    end
    S.send(ed, text)
end

local function stop(ed)
    if not S.busy then
        return
    end
    local name = S.backend
    S.queue = {}
    line_start(ed)
    local svc = name and not builtin(name) and ed:service("agent.backend." .. name)
    if S.aborting and (svc or S.job) then
        return
    end
    S.aborting = false
    -- The prompt in flight is no longer wanted, even if its process ends.
    S.sent, S.resent = nil, false
    -- pi, and a plugin backend whose `stop` returns true, end the turn
    -- themselves, with a `done`: until then a prompt waits, so that
    -- `done` is not taken for the next turn's.
    local waits = false
    if svc then
        -- A stop that fails does not hold the dock: the turn ends here.
        local ok, w = pcall(svc.stop, ed)
        waits = ok and w == true
        if not ok then
            line_start(ed)
            put(ed, "  ! " .. tostring(w) .. "\n", "ui.sign.error")
        end
    elseif name == "pi" and S.job then
        S.job:write(proto.pi.abort())
        waits = true
    end
    if waits then
        S.aborting = true
        S.abort_id = (S.abort_id or 0) + 1
        local id = S.abort_id
        put(ed, "  — stopping\n", "ui.panel.footer")
        -- A backend slow to answer does not hold the dock forever: the
        -- prompts asked meanwhile go on, and the stopped turn's `done`,
        -- when it comes, is dropped (pi keeps its conversation).
        ed:after(ABORT_WAIT_MS, function(ed)
            if S.aborting and S.abort_id == id then
                S.stale = (S.stale or 0) + 1
                S.aborting = false
                set_busy(ed, false)
                line_start(ed)
                put(ed, "  — stopped (no answer)\n\n", "ui.panel.footer")
                local nxt = table.remove(S.queue, 1)
                if nxt then
                    S.send(ed, nxt)
                end
            end
        end)
        return
    end
    if S.job then
        -- Claude Code reads no abort: the process goes, and the next
        -- prompt resumes its session.
        drop_job()
    end
    set_busy(ed, false)
    put(ed, "  — stopped\n\n", "ui.panel.footer")
end

local function open_panel(ed)
    S.panel = ed:panel({
        kind = "dock",
        side = "right",
        size = "40%",
        title = "Agent",
        -- A dock draws its title and header, not a footer: the keys go
        -- in the header.
        header = "i ask  C-c stop  n new  F files  q close",
        panes = { { buffer = S.log } },
        focus = 1,
    })
    local v = ed:panel_pane(S.panel, 1)
    ed:set("soft-wrap", true, v)
    -- Markers stay with the document; the ranges appended while nothing
    -- showed the log are marked now.
    flush_marks(ed)
    S.length = ed:len(v)
    local last = ed:move_graphemes(v, ed:len(v), -1)
    pcall(ed.set_ranges, ed, v, { last, last })
end

local function close_panel(ed)
    if S.panel ~= nil then
        pcall(ed.panel_close, ed, S.panel)
    end
    S.panel = nil
end

ed:command("agent", "Toggle the agent's chat dock (space a)", function(ed)
    if alive(ed) then
        close_panel(ed)
    else
        open_panel(ed)
        flush_marks(ed)
    end
end)

ed:command("agent-ask", "Ask the agent something", function(ed, arg)
    if arg and arg ~= "" then
        if not alive(ed) then
            open_panel(ed)
        end
        ask(ed, arg)
        return
    end
    ed:task(function(ed)
        local text = ed:input("ask: ")
        if text then
            if not alive(ed) then
                open_panel(ed)
            end
            ask(ed, text)
        end
    end)
end)

ed:command("agent-ask-selection", "Ask the agent about the selection, with its file and lines", function(ed)
    local v = ed:focus()
    if v == nil then
        return
    end
    -- The primary range, half-open; a cursor covers one character, of
    -- however many bytes.
    local r = ed:ranges(v)
    local p = (ed:primary(v) - 1) * 2 + 1
    local a, b = math.min(r[p], r[p + 1]), math.max(r[p], r[p + 1])
    if b == a or ed:move_graphemes(v, a, 1) == b then
        -- A cursor (one grapheme cluster: a CRLF break, an emoji with its
        -- modifiers): its whole line.
        local line = ed:lines(v, { a })[1]
        local spans = ed:line_spans(v, { line })
        a, b = spans[1], spans[2]
    end
    b = math.min(b, ed:len(v))
    local text = ed:text(v, a, b)
    -- The last line is the last cluster's.
    local lines = ed:lines(v, { a, math.max(a, ed:move_graphemes(v, b, -1)) })
    local file = ed:path(v) or "(buffer)"
    ed:task(function(ed)
        local q = ed:input("ask about " .. (path.name(file) or file) .. ": ")
        if q == nil then
            return
        end
        local msg = string.format(
            "In `%s`, lines %d-%d:\n```\n%s\n```\n%s",
            file,
            lines[1] + 1,
            lines[2] + 1,
            (string.gsub(text, "\r?\n$", "")),
            q
        )
        if not alive(ed) then
            open_panel(ed)
        end
        ask(ed, msg)
    end)
end)

ed:command("agent-stop", "Stop the agent's turn", stop)

ed:command("agent-new", "Start a new agent session", function(ed)
    stop(ed)
    drop_job()
    S.queue = {}
    set_busy(ed, false)
    S.sessions = {}
    S.backend = nil
    S.edited = {}
    line_start(ed)
    put(ed, "── new session ──\n\n", "ui.panel.footer")
end)

ed:command("agent-do", "An agent dock key's action (bound in the dock)", function(ed, arg)
    if arg == "ask" then
        ed:run("agent-ask")
    elseif arg == "stop" then
        stop(ed)
    elseif arg == "new" then
        ed:run("agent-new")
    elseif arg == "files" then
        ed:run("agent-files")
    elseif arg == "close" then
        close_panel(ed)
    end
end)

ed:bind_local(S.log, "normal", {
    i = "agent-do ask",
    a = "agent-do ask",
    ret = "agent-do ask",
    ["C-c"] = "agent-do stop",
    n = "agent-do new",
    F = "agent-do files",
    q = "agent-do close",
})

ed:segment("agent", function(ed, v)
    if S.busy then
        return "● agent"
    end
    return nil
end)

-- For other plugins: ask, and what was edited.
ed:provide("agent", {
    ask = function(ed, text)
        if not alive(ed) then
            open_panel(ed)
        end
        ask(ed, text)
        return true
    end,
    edited = function(ed)
        local list = {}
        for p, n in pairs(S.edited) do
            list[#list + 1] = { path = p, edits = n }
        end
        table.sort(list, function(x, y)
            return x.path < y.path
        end)
        return list
    end,
    busy = function(ed)
        return S.busy
    end,
})

-- agent-files (if present) is loaded now, so it hears the first edit.
pcall(ed.run, ed, "agent-files-do", "load")
