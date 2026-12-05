-- Compiling and judging (Stage 13e port of cptui's runner): one compile,
-- then each testcase in turn, through `ed:run` (the plugin's `run:`
-- grants), in the problem's folder. Not a sandbox: run only code you trust.

local config = require("./config")
local util = require("./util")

local M = { running = {} }

-- Whitespace differences ignored: line ends, trailing blanks and lines.
function M.normalize(text)
    text = string.gsub(string.gsub(text or "", "\r\n", "\n"), "\r", "\n")
    local lines = string.split(text, "\n")
    for i, line in ipairs(lines) do
        lines[i] = string.gsub(line, "%s+$", "")
    end
    while #lines > 0 and lines[#lines] == "" do
        table.remove(lines)
    end
    return table.concat(lines, "\n")
end

function M.compare(expected, actual)
    local a, b = M.normalize(expected), M.normalize(actual)
    if a == b then
        return "AC"
    end
    local function tokens(s)
        local out = {}
        for token in string.gmatch(s, "%S+") do
            out[#out + 1] = token
        end
        return table.concat(out, "\0")
    end
    return tokens(a) == tokens(b) and "AC" or "WA"
end

local function expand(command, vars)
    local out = {}
    for _, arg in ipairs(command) do
        out[#out + 1] = (string.gsub(arg, "%$%((%u+)%)", function(key)
            return vars[key] or ""
        end))
    end
    return out
end

local function truncate(ed, text)
    local limit = math.max(1, config.get(ed, "output-limit"))
    if #text > limit then
        return string.sub(text, 1, limit) .. "\n… (truncated)"
    end
    return text
end

-- Stops the run (there is at most one, of any problem): what runs is
-- killed, what is left is not started. `ed:stop_runs` kills every run of
-- the plugin's, so every state is cancelled (review of 13e).
function M.stop(ed)
    local any = false
    for _, state in pairs(M.running) do
        state.cancelled = true
        any = true
    end
    if any then
        ed:stop_runs()
    end
end

-- Compiles `problem` and runs testcases `indices`, in a task; `update(p)`
-- after each step (the results view redraws).
function M.run(ed, problem, indices, update)
    -- One run at a time, of any problem: cp-stop kills all of the
    -- plugin's runs (review of 13e).
    assert(next(M.running) == nil, "Tests are already running; cp-stop first")
    local state = { cancelled = false }
    M.running[problem.dir] = state
    local ok, failure = pcall(function()
        problem.compile_error = nil
        problem.compiling = true
        for _, index in ipairs(indices) do
            problem.tests[index].result = { verdict = "RUNNING" }
        end
        update(problem)
        local source = problem.dir .. "/" .. problem.meta.source
        local ext = string.match(source, "%.([^%.]+)$")
        local lang = config.languages[ext]
        assert(lang, "No compiler/runner configured for ." .. tostring(ext))
        local bin_dir = config.bin_dir()
        assert(ed:fs_mkdir(bin_dir))
        local vars = { FNAME = source, BIN = bin_dir .. "/" .. string.sub(hash.sha256(problem.dir), 1, 16), DIR = problem.dir }
        if ext == "java" then
            assert(ed:fs_mkdir(vars.BIN .. ".d"))
        end
        local limit = math.max(1, config.get(ed, "output-limit"))
        local function execute(command, stdin, timeout)
            if state.cancelled then
                return nil, "Cancelled"
            end
            return ed:run({
                cmd = expand(command, vars),
                cwd = problem.dir,
                stdin = stdin,
                timeout_ms = timeout,
                max_output = limit + 1,
            })
        end
        if lang.compile then
            local compiled, err = execute(lang.compile, nil, 60000)
            if not compiled or compiled.code ~= 0 or compiled.signal or compiled.timed_out then
                problem.compiling = false
                local text = compiled and ((compiled.stderr or "") .. (compiled.stdout or "")) or tostring(err)
                problem.compile_error = truncate(ed, text)
                if compiled and compiled.timed_out then
                    problem.compile_error = "Compilation timed out\n" .. problem.compile_error
                end
                for _, index in ipairs(indices) do
                    problem.tests[index].result = { verdict = state.cancelled and "CANCELLED" or "CE" }
                end
                update(problem)
                return
            end
        end
        problem.compiling = false
        local time_limit = tonumber(problem.meta.time_limit_ms) or 0
        local base = time_limit > 0 and time_limit or config.get(ed, "timeout")
        local timeout = math.max(100, base * config.get(ed, "timeout-percent") // 100)
        for _, index in ipairs(indices) do
            local tc = problem.tests[index]
            if state.cancelled then
                tc.result = { verdict = "CANCELLED" }
            else
                local result, err = execute(lang.run, tc.input, timeout)
                local verdict = "RE"
                if state.cancelled then
                    verdict = "CANCELLED"
                elseif result and result.timed_out then
                    verdict = "TLE"
                elseif result and result.code == 0 and not result.signal then
                    verdict = util.trim(tc.expected) == "" and "DONE" or M.compare(tc.expected, result.stdout)
                end
                tc.result = {
                    verdict = verdict,
                    stdout = truncate(ed, result and result.stdout or ""),
                    stderr = truncate(ed, result and result.stderr or tostring(err or "")),
                    elapsed_ms = result and math.floor(result.ms) or nil,
                    timeout_ms = timeout,
                    code = result and result.code,
                    output_truncated = result ~= nil and (result.truncated or #result.stdout > limit),
                }
            end
            update(problem)
        end
    end)
    M.running[problem.dir] = nil
    problem.compiling = false
    if not ok then
        problem.compile_error = tostring(failure)
        for _, index in ipairs(indices) do
            local r = problem.tests[index].result
            if r and r.verdict == "RUNNING" then
                problem.tests[index].result = { verdict = "CE" }
            end
        end
        update(problem)
        ed:notify("cp: the run failed: " .. tostring(failure))
    end
end

return M
