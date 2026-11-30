-- The Competitive Companion and browser-extension receiver (Stage 13e port
-- of cptui's): the Python bridge listens on 127.0.0.1 and passes each HTTP
-- request to the plugin as a JSON-RPC line on its stdout; the answer goes
-- back on its stdin. Requests are handled in tasks (they read and write
-- the workspace). It never starts by itself; stopping it or unloading the
-- plugin ends the bridge.

local bridge = require("./bridge")
local config = require("./config")
local storage = require("./storage")
local util = require("./util")

local M = { job = nil, alive = false, port = nil, status = "Receiver stopped" }
local batches = {}
-- Hooks for the plugin (set by init): open a received problem.
M.on_problem = nil

local function say(ed, message)
    -- Kept without the prefix: `cp-receive status` adds it.
    M.status = (string.gsub(message, "^cp: ", ""))
    ed:notify(message)
end

function M.allowed_origin(origin)
    if type(origin) ~= "string" then
        return false
    end
    if string.match(origin, "^chrome%-extension://[%w%-]+$") or string.match(origin, "^moz%-extension://[%w%-]+$") then
        return true
    end
    local host = string.match(origin, "^https://([^/:]+)$")
    if not host then
        return false
    end
    for _, base in ipairs({ "codeforces.com", "atcoder.jp", "vjudge.net" }) do
        if host == base or string.sub(host, -#base - 1) == "." .. base then
            return true
        end
    end
    return false
end

-- CORS headers for `origin`; nil without one (an empty table would encode
-- as a JSON array).
local function cors(origin)
    if not origin then
        return nil
    end
    return {
        ["Access-Control-Allow-Origin"] = origin,
        ["Access-Control-Allow-Headers"] = "content-type",
        ["Access-Control-Allow-Methods"] = "POST, OPTIONS",
        ["Access-Control-Allow-Private-Network"] = "true",
    }
end

function M.validate_task(task)
    if type(task) ~= "table" or type(task.name) ~= "string" or util.trim(task.name) == "" or #task.name > 4096 then
        return false
    end
    for _, key in ipairs({ "group", "url" }) do
        if task[key] ~= nil and type(task[key]) ~= "string" then
            return false
        end
    end
    if task.batch ~= nil then
        if type(task.batch) ~= "table" or (task.batch.id ~= nil and type(task.batch.id) ~= "string") then
            return false
        end
        if task.batch.size ~= nil and (type(task.batch.size) ~= "number" or task.batch.size < 1) then
            return false
        end
    end
    if task.tests ~= nil then
        if type(task.tests) ~= "table" or #task.tests > 1000 then
            return false
        end
        for _, tc in ipairs(task.tests) do
            if type(tc) ~= "table" or type(tc.input) ~= "string" or type(tc.output) ~= "string" then
                return false
            end
        end
    end
    return true
end

local function on_task(ed, task)
    if not M.validate_task(task) then
        return 400, "Invalid Competitive Companion task"
    end
    local dir, meta = storage.create_problem(ed, task)
    local batch = task.batch or {}
    local key = batch.id or dir
    batches[key] = (batches[key] or 0) + 1
    say(ed, "cp: imported " .. meta.name .. " → " .. dir)
    if config.get(ed, "open-on-receive") and (not batch.id or batches[key] == 1) and M.on_problem then
        M.on_problem(ed, dir, meta)
    end
    return 200, "OK"
end

local function url_key(platform, url)
    if platform == "Codeforces" then
        local contest, index = string.match(url, "codeforces%.com/[%w]+/(%d+)/problem/(%w+)")
        if not contest then
            contest, index = string.match(url, "codeforces%.com/problemset/problem/(%d+)/(%w+)")
        end
        return contest and (contest .. "/" .. string.upper(index))
    elseif platform == "AtCoder" then
        local contest, index = string.match(url, "atcoder%.jp/contests/([^/]+)/tasks/([^/?#]+)")
        return contest and (contest .. "/" .. index)
    elseif platform == "VJudge" then
        local index = string.match(url, "vjudge%.net/problem/([^/?#]+)")
        return index and ("vjudge/" .. index)
    end
    return nil
end

function M.solution_dir(ed, problem)
    local platform = problem.platform or "Codeforces"
    local want
    if platform == "Codeforces" and problem.contest_id and problem.index then
        want = tostring(problem.contest_id) .. "/" .. string.upper(tostring(problem.index))
    elseif platform == "AtCoder" and problem.contest_id and problem.index then
        want = tostring(problem.contest_id) .. "/" .. tostring(problem.index)
    elseif platform == "VJudge" and problem.index then
        want = "vjudge/" .. tostring(problem.index)
    end
    for _, p in ipairs(storage.list_problems(ed)) do
        if want and url_key(platform, p.meta.url or "") == want then
            return p.dir .. "/solutions"
        end
    end
    local title = problem.title
    if type(title) ~= "string" or util.trim(title) == "" or title == "problem" then
        title = platform .. "-" .. tostring(problem.contest_id or "") .. "-" .. tostring(problem.index or "")
    end
    return config.workspace(ed) .. "/" .. storage.problem_folder(title) .. "/solutions"
end

-- Mistral OCR of an image-only source (VJudge), through the `mistral`
-- secret and a `net:api.mistral.ai` grant. In a task.
local function ocr(ed, file)
    local key, why = ed:secret("mistral")
    assert(key and key ~= "", "OCR needs the mistral secret ([secrets] mistral = { env = \"MISTRAL_API_KEY\" }): " .. tostring(why))
    local response, err = ed:http({
        url = "https://api.mistral.ai/v1/ocr",
        method = "POST",
        timeout_ms = 90000,
        headers = { ["Content-Type"] = "application/json", Authorization = "Bearer " .. key },
        body = json.encode({
            model = "mistral-ocr-latest",
            include_image_base64 = false,
            document = { type = "image_url", image_url = "data:" .. (file.image_mime or "image/png") .. ";base64," .. file.image_base64 },
        }),
    })
    assert(response and response.status >= 200 and response.status < 300, err or ("Mistral OCR: HTTP " .. tostring(response and response.status)))
    local data = json.decode(response.body)
    assert(data and type(data.pages) == "table", "Invalid OCR response")
    local pages = {}
    for _, page in ipairs(data.pages) do
        if type(page.markdown) == "string" then
            pages[#pages + 1] = page.markdown
        end
    end
    local text = util.trim(table.concat(pages, "\n"))
    if string.sub(text, 1, 3) == "```" then
        text = string.gsub(string.gsub(text, "^```[^\n]*\n", ""), "\n```%s*$", "")
    end
    assert(util.trim(text) ~= "", "OCR returned no text")
    return text
end

function M.save_solutions(ed, batch)
    local dir, paths = M.solution_dir(ed, batch.problem), {}
    assert(ed:fs_mkdir(dir))
    for _, file in ipairs(batch.files) do
        local stem = storage.sanitize(file.handle or "user") .. "_" .. storage.sanitize(tostring(file.submission_id))
        if file.image_base64 then
            local ext = ({ ["image/jpeg"] = "jpg", ["image/webp"] = "webp" })[file.image_mime] or "png"
            local image = dir .. "/" .. stem .. "." .. ext
            -- Decoded in pieces, each waiting on a cheap stat so the next
            -- resumes with a fresh budget (review of 13e: a large image ran
            -- past one resume's).
            local bytes = util.base64_decode(file.image_base64, function()
                ed:fs_stat(dir)
            end)
            if bytes and not storage.exists(ed, image) then
                storage.write(ed, image, bytes)
            end
        end
        local source, failure = file.source or "", nil
        if util.trim(source) == "" then
            if file.image_base64 then
                local ok, value = pcall(ocr, ed, file)
                if ok then
                    source = value
                else
                    failure = tostring(value)
                end
            else
                failure = "Source has neither text nor image"
            end
        end
        local p = dir .. "/" .. stem .. "." .. (failure and "ocr-error.txt" or storage.sanitize(file.ext or "txt"))
        if not storage.exists(ed, p) then
            storage.write(ed, p, failure and ("OCR failed: " .. failure .. "\n") or source)
        end
        paths[#paths + 1] = p
    end
    say(ed, "cp: solutions saved → " .. dir)
    return dir, paths
end

-- One HTTP request from the bridge: its answer. In a task.
function M.handle(ed, req)
    local origin = req.headers and req.headers.origin
    if req.path ~= "/" and req.path ~= "/solutions" and req.path ~= "/solutions/progress" then
        return { status = 404, body = "Not found" }
    end
    if (origin and not M.allowed_origin(origin)) or (req.path ~= "/" and not origin) then
        return { status = 403, body = "Forbidden origin" }
    end
    local headers = cors(origin)
    if req.method == "OPTIONS" then
        return { status = 204, headers = headers, body = "" }
    end
    if req.method ~= "POST" then
        return { status = 405, headers = headers, body = "Use POST" }
    end
    local okj, data = pcall(json.decode, req.body or "")
    if not okj or type(data) ~= "table" then
        return { status = 400, headers = headers, body = "Invalid JSON" }
    end
    local status, body
    if req.path == "/" then
        status, body = on_task(ed, data)
    elseif req.path == "/solutions" then
        if type(data.problem) ~= "table" or type(data.files) ~= "table" or #data.files == 0 or #data.files > 100 then
            return { status = 400, headers = headers, body = "Invalid solutions batch" }
        end
        for _, file in ipairs(data.files) do
            if type(file) ~= "table" or (type(file.submission_id) ~= "number" and type(file.submission_id) ~= "string") then
                return { status = 400, headers = headers, body = "Invalid solution" }
            end
            for _, key in ipairs({ "source", "ext", "handle", "image_base64", "image_mime" }) do
                if file[key] ~= nil and type(file[key]) ~= "string" then
                    return { status = 400, headers = headers, body = "Invalid solution field" }
                end
            end
        end
        -- Saved after the answer: OCR can take a while.
        ed:task(function(ed)
            local ok, err = pcall(M.save_solutions, ed, data)
            if not ok then
                say(ed, "cp: saving solutions failed: " .. tostring(err))
            end
        end)
        status, body = 202, json.encode({ accepted = #data.files })
    else
        say(ed, "cp: solutions " .. tostring(data.stage or "") .. " " .. tostring(data.completed or 0) .. "/" .. tostring(data.total or 0))
        status, body = 204, ""
    end
    return { status = status, headers = headers, body = body }
end

local function send(message)
    if M.job then
        M.job:write(json.encode(message) .. "\n")
    end
end

-- The bridge's stdout: one JSON-RPC message per line.
local pending = ""
local function on_stdout(ed, text)
    pending = pending .. text
    while true do
        local nl = string.find(pending, "\n", 1, true)
        if not nl then
            break
        end
        local line = string.sub(pending, 1, nl - 1)
        pending = string.sub(pending, nl + 1)
        local ok, msg = pcall(json.decode, line)
        if ok and type(msg) == "table" then
            if msg.id == 0 and type(msg.result) == "table" then
                M.alive = true
                M.port = msg.result.port
                say(ed, "cp: receiving on http://127.0.0.1:" .. tostring(msg.result.port))
            elseif msg.method == "http" and msg.id ~= nil then
                local id, req = msg.id, msg.params or {}
                ed:task(function(ed)
                    local okh, res = pcall(M.handle, ed, req)
                    if not okh then
                        ed:notify("cp receiver: " .. tostring(res))
                        res = { status = 500, body = "Receiver error" }
                    end
                    send({ jsonrpc = "2.0", id = id, result = res })
                end)
            end
        end
    end
end

-- Starts the bridge on cp-port (it must be free: one receiver per port).
function M.start(ed)
    if M.job and M.job:running() then
        say(ed, "cp: already receiving on port " .. tostring(M.port or config.get(ed, "port")))
        return
    end
    local port = config.get(ed, "port")
    local workspace = config.workspace(ed)
    assert(ed:fs_mkdir(workspace))
    local stderr = ""
    pending = ""
    batches = {}
    M.alive, M.port = false, nil
    say(ed, "cp: starting the receiver on port " .. tostring(port))
    local this
    this = ed:spawn({
        cmd = { "python3", "-u", "-c", bridge, "--port", tostring(port) },
        cwd = workspace,
        on_stdout = on_stdout,
        on_stderr = function(ed, text)
            stderr = string.sub(stderr .. text, -4000)
        end,
        on_exit = function(ed, code, signal, err)
            -- Stopped (cp-receiver-stop said so), or replaced by a newer
            -- bridge: this late exit is not the current one's (review of
            -- 13e: it cleared a bridge started since).
            if this ~= nil and M.job ~= this then
                return
            end
            local was = M.alive
            M.job, M.alive = nil, false
            local detail = util.trim(stderr)
            detail = detail ~= "" and (": " .. string.match(detail, "[^\n]*$")) or ""
            if err then
                say(ed, "cp: the receiver could not start: " .. err)
            elseif not was and signal == nil then
                say(ed, "cp: the receiver stopped (port " .. tostring(port) .. " in use by cptui or Neovim?)" .. detail)
            else
                -- Not asked to stop (review of 13e: a bridge killed by the
                -- output cap of a long-lived job was silently gone).
                say(ed, "cp: the receiver stopped unexpectedly ("
                    .. (signal and ("signal " .. tostring(signal)) or ("exit " .. tostring(code)))
                    .. ")" .. detail .. "; cp-receive starts it again")
            end
        end,
    })
    M.job = this
    send({ jsonrpc = "2.0", id = 0, method = "ping" })
end

function M.stop(ed)
    local job = M.job
    M.job, M.alive = nil, false
    if job then
        job:kill()
    end
    say(ed, "cp: receiver stopped")
end

return M
