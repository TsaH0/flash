-- The cptui workspace on disk, byte-compatible with the cptui TUI, its
-- Neovim plugin and its Greed plugin (Stage 13e port):
--   <workspace>/[<contest>/]<full-title>/{source, tests/{N.in,N.out,tests.json}, .cptui/problem.toml}
-- Every function that touches files takes the task's `ed`.

local config = require("./config")
local util = require("./util")

local M = {}

local function read(ed, p)
    return ed:fs_read(p)
end
local function write(ed, p, data)
    local ok, err = ed:fs_write(p, data)
    assert(ok, err)
end
M.read, M.write = read, write

function M.dirname(p)
    return string.match(p, "^(.*)/[^/]*$") or "."
end
function M.basename(p)
    return string.match(p, "([^/]+)/*$") or p
end
local function entries(ed, p)
    return ed:fs_list(p, { hidden = true }) or {}
end

function M.exists(ed, p)
    return ed:fs_stat(p) ~= nil
end

--- Same rules as cptui's `config::sanitize`.
function M.sanitize(name)
    -- One '_' per non-ASCII character, as Rust iterates chars, not bytes.
    local out = string.gsub(string.gsub(string.gsub(name or "", "[\194-\244][\128-\191]*", "_"), "[^%w%-_%. ]", "_"), " ", "-")
    out = string.gsub(string.gsub(out, "^[%.%-_]+", ""), "[%.%-_]+$", "")
    return out == "" and "problem" or out
end

--- "A. Foo" -> "A", "C1 - Bar" -> "C1"; otherwise a sanitized slug (<= 24).
function M.problem_id(name)
    local trimmed = util.trim(name or "")
    local code = string.match(trimmed, "^(%w%w?%w?)[%. %-:\t]")
    if code then
        return string.upper(code)
    end
    return string.sub(M.sanitize(trimmed), 1, 24)
end

--- "Codeforces - Codeforces Round 999" -> "Codeforces-Round-999".
function M.contest_name(group)
    group = group or ""
    local last
    local from = 1
    while true do
        local s = string.find(group, " - ", from, true)
        if not s then
            break
        end
        last, from = s, s + 1
    end
    return M.sanitize(last and string.sub(group, last + 3) or group)
end

-- Minimal TOML for the flat ProblemMeta table cptui writes.
local META_KEYS = {
    { "id", "string" }, { "name", "string" }, { "group", "string" }, { "url", "string" },
    { "interactive", "bool" }, { "memory_limit_mb", "int" }, { "time_limit_ms", "int" },
    { "status", "string" }, { "source", "string" }, { "batch_id", "string" },
}

local function toml_string(s)
    s = string.gsub(s, "\\", "\\\\")
    s = string.gsub(s, '"', '\\"')
    s = string.gsub(s, "\n", "\\n")
    s = string.gsub(s, "\t", "\\t")
    return '"' .. s .. '"'
end

function M.encode_meta(meta)
    local lines = {}
    for _, kv in ipairs(META_KEYS) do
        local key, kind = kv[1], kv[2]
        local v = meta[key]
        if kind == "string" then
            lines[#lines + 1] = key .. " = " .. toml_string(tostring(v or ""))
        elseif kind == "bool" then
            lines[#lines + 1] = key .. " = " .. tostring(v == true)
        else
            lines[#lines + 1] = key .. " = " .. tostring(math.floor(tonumber(v) or 0))
        end
    end
    return table.concat(lines, "\n") .. "\n"
end

local ESC = { n = "\n", t = "\t", r = "\r", ['"'] = '"', ["\\"] = "\\" }

function M.decode_meta(raw)
    local meta = {}
    for line in string.gmatch(raw or "", "[^\n]+") do
        local key, value = string.match(line, "^%s*([%w_]+)%s*=%s*(.-)%s*$")
        if key then
            if string.sub(value, 1, 1) == '"' then
                meta[key] = (string.gsub(string.sub(value, 2, -2), "\\(.)", function(c)
                    return ESC[c] or c
                end))
            elseif string.sub(value, 1, 1) == "'" then
                meta[key] = string.sub(value, 2, -2)
            elseif value == "true" or value == "false" then
                meta[key] = value == "true"
            else
                meta[key] = tonumber(value) or value
            end
        end
    end
    meta.source = (meta.source and meta.source ~= "") and meta.source or "main.cpp"
    return meta
end

function M.ensure_source(ed, dir, source)
    assert(type(source) == "string" and source ~= "" and not string.find(source, "[/\\]") and source ~= "." and source ~= "..", "CP source must be a filename")
    local p = dir .. "/" .. source
    if not M.exists(ed, p) then
        write(ed, p, config.template_text(ed, source))
    end
    return p
end

--- The full title as the directory; the short id only in the metadata.
function M.problem_folder(name)
    local slug = M.sanitize(util.trim(name or ""))
    -- Room for collision suffixes within the filesystem's component limit.
    if #slug > 220 then
        slug = string.sub(slug, 1, 207) .. "-" .. string.sub(hash.sha256(name), 1, 12)
    end
    return slug
end

local function same_problem(meta, task)
    local url, previous = task.url or "", meta.url or ""
    if url ~= "" or previous ~= "" then
        return url ~= "" and url == previous
    end
    return meta.name == (task.name or "") and meta.group == (task.group or "")
end

local function problem_dir(ed, parent, task)
    local base = parent .. "/" .. M.problem_folder(task.name)
    local function available(dir)
        if not M.exists(ed, dir) then
            return true
        end
        local raw = read(ed, dir .. "/.cptui/problem.toml")
        return raw ~= nil and same_problem(M.decode_meta(raw), task)
    end
    if available(base) then
        return base
    end
    -- Equal titles, sanitization collisions and unrelated directories never
    -- overwrite another problem's metadata or tests.
    local identity = task.url
    if not identity or identity == "" then
        identity = (task.name or "") .. "\0" .. (task.group or "")
    end
    local unique = base .. "-" .. string.sub(hash.sha256(identity), 1, 12)
    local dir, n = unique, 2
    while not available(dir) do
        dir, n = unique .. "-" .. n, n + 1
    end
    return dir
end

--- Creates (or refreshes) a problem from a Competitive Companion task; its
--- directory and metadata. Existing short-id folders are not renamed.
function M.create_problem(ed, task)
    local root = config.workspace(ed)
    local ext = config.get(ed, "import-language")
    if ext == "auto" then
        ext = nil
    end
    local batch = task.batch or {}
    local is_contest = (tonumber(batch.size) or 1) > 1
    local parent = root
    if is_contest then
        parent = root .. "/" .. M.contest_name(task.group)
        assert(ed:fs_mkdir(parent .. "/.cptui"))
        -- cptui's `started_at` is optional; Dragon plugins read no clock.
        write(ed, parent .. "/.cptui/contest.toml", "name = " .. toml_string(M.contest_name(task.group))
            .. "\nbatch_id = " .. toml_string(batch.id or "") .. "\n")
    end
    local id = M.problem_id(task.name)
    local dir = problem_dir(ed, parent, task)
    local previous = read(ed, dir .. "/.cptui/problem.toml")
    local old = previous and M.decode_meta(previous)
    local source = old and old.source or config.source_for(ed, ext)
    local meta = {
        id = id,
        name = task.name or id,
        group = task.group or "",
        url = task.url or "",
        interactive = task.interactive == true,
        memory_limit_mb = task.memoryLimit or 0,
        time_limit_ms = task.timeLimit or 0,
        status = "Unopened",
        source = source,
        batch_id = batch.id or "",
    }
    assert(ed:fs_mkdir(dir .. "/tests"))
    assert(ed:fs_mkdir(dir .. "/.cptui"))
    M.ensure_source(ed, dir, source)
    local tests = {}
    for _, t in ipairs(task.tests or {}) do
        tests[#tests + 1] = { input = t.input or "", expected = t.output or "", kind = "sample" }
    end
    -- Received again (review of 13e; owner, 2026-11-30, unlike cptui): the
    -- samples are refreshed, but the user's custom tests and the status
    -- stay; with no new samples, the old ones stay too.
    if old then
        meta.status = old.status or meta.status
        local fresh = #tests > 0
        for _, t in ipairs(M.load_tests(ed, dir)) do
            if t.kind == "custom" or not fresh then
                tests[#tests + 1] = t
            end
        end
    end
    M.save_meta(ed, dir, meta)
    M.save_tests(ed, dir, tests)
    return dir, meta
end

function M.save_meta(ed, dir, meta)
    assert(ed:fs_mkdir(dir .. "/.cptui"))
    write(ed, dir .. "/.cptui/problem.toml", M.encode_meta(meta))
end

--- From `p` up to the directory holding `.cptui/problem.toml`, or nil.
function M.find_problem_dir(ed, p)
    if p == nil then
        return nil
    end
    p = config.resolve(p)
    local info, why = ed:fs_stat(p)
    -- No grant: say so (it names the line to add), not "not a problem".
    if not info and why and string.find(why, "may not", 1, true) then
        error(why, 0)
    end
    if not info or info.kind ~= "dir" then
        p = M.dirname(p)
    end
    while p ~= "" do
        if M.exists(ed, p .. "/.cptui/problem.toml") then
            return p
        end
        local parent = M.dirname(p)
        if parent == p or p == "/" or parent == "." then
            break
        end
        p = parent
    end
    return nil
end

--- A problem's metadata and tests, from its directory; nil without one.
function M.load_problem(ed, dir)
    local raw = read(ed, dir .. "/.cptui/problem.toml")
    if not raw then
        return nil
    end
    return { dir = dir, meta = M.decode_meta(raw), tests = M.load_tests(ed, dir) }
end

function M.load_tests(ed, dir)
    local tdir = dir .. "/tests"
    local kinds = {}
    local ok, index = pcall(json.decode, read(ed, tdir .. "/tests.json") or "")
    if ok and type(index) == "table" then
        for _, e in ipairs(index.entries or {}) do
            kinds[e.number] = e.type
        end
    end
    local numbers = {}
    for _, entry in ipairs(entries(ed, tdir)) do
        local n = entry.kind ~= "dir" and tonumber(string.match(entry.name, "^(%d+)%.in$"))
        if n then
            numbers[#numbers + 1] = n
        end
    end
    table.sort(numbers)
    local tests = {}
    for _, n in ipairs(numbers) do
        tests[#tests + 1] = {
            input = read(ed, string.format("%s/%d.in", tdir, n)) or "",
            expected = read(ed, string.format("%s/%d.out", tdir, n)) or "",
            kind = kinds[n] == "custom" and "custom" or "sample",
        }
    end
    return tests
end

--- Rewrites the tests as contiguous 1..N files and cptui's tests.json.
function M.save_tests(ed, dir, tests)
    local tdir = dir .. "/tests"
    assert(ed:fs_mkdir(tdir))
    for _, entry in ipairs(entries(ed, tdir)) do
        local name = entry.name
        if entry.kind ~= "dir" and (string.match(name, "^%d+%.in$") or string.match(name, "^%d+%.out$")) then
            assert(ed:fs_remove(entry.path))
        end
    end
    local index = {}
    for i, t in ipairs(tests) do
        write(ed, string.format("%s/%d.in", tdir, i), t.input or "")
        write(ed, string.format("%s/%d.out", tdir, i), t.expected or "")
        index[#index + 1] = { number = i, type = t.kind == "custom" and "custom" or "sample" }
    end
    write(ed, tdir .. "/tests.json", json.encode({ entries = index }))
end

--- Sort key so problem 2 comes before 10 and A before B.
local function natural(p)
    return (string.gsub(p, "%d+", function(d)
        return string.format("%012d", tonumber(d))
    end))
end

function M.sort_problems(list)
    table.sort(list, function(a, b)
        return natural(a.dir) < natural(b.dir)
    end)
    return list
end

--- The problems beside `dir` (a contest's), in contest order.
function M.contest_problems(ed, dir)
    local parent = M.dirname(dir)
    local out = {}
    for _, entry in ipairs(entries(ed, parent)) do
        if entry.kind == "dir" then
            local p = M.load_problem(ed, parent .. "/" .. entry.name)
            if p then
                out[#out + 1] = p
            end
        end
    end
    return M.sort_problems(out)
end

--- Every problem in the workspace (a problem, or contest/problem).
function M.list_problems(ed)
    local root = config.workspace(ed)
    local out = {}
    local function scan(dir, depth)
        local p = M.load_problem(ed, dir)
        if p then
            out[#out + 1] = p
        end
        -- A problem does not end the scan: cptui can make the workspace
        -- itself one (for ~/cp/main.cpp), with every other problem inside
        -- it (owner's report, 2026-12-02). Its tests, solutions and hidden
        -- directories are still skipped below.
        if depth == 0 then
            return
        end
        for _, entry in ipairs(entries(ed, dir)) do
            local name = entry.name
            if entry.kind == "dir" and string.sub(name, 1, 1) ~= "." and name ~= "tests" and name ~= "solutions" then
                scan(dir .. "/" .. name, depth - 1)
            end
        end
    end
    if M.exists(ed, root) then
        scan(root, 3)
    end
    return M.sort_problems(out)
end

return M
