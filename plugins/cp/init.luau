-- Competitive programming (Stage 13b; design "CP (13b)"), on the plugin
-- API only: problems on disk (./problems/<name>/ with main.cpp or
-- main.py and tests/<n>.in, <n>.out), compiled and run against their
-- tests under a time limit, the verdicts in a bottom dock. No default
-- grants: plugin.toml says what to allow.

local ed = ...
local judge = require("./judge")

-- The time limit per test, and the compile's.
local LIMIT_MS = 2000
local COMPILE_MS = 60000

local S = {
    out = ed:buffer({ name = "cp://verdicts", text = "", read_only = true }),
    dock = nil,
}

local function dock_alive(ed)
    return S.dock ~= nil and (pcall(ed.panel_pane, ed, S.dock, 1))
end

local function show(ed, title, text)
    ed:set_text(S.out, text)
    if not dock_alive(ed) then
        S.dock = ed:panel({
            kind = "dock",
            side = "bottom",
            size = "35%",
            title = "CP",
            header = title,
            panes = { { buffer = S.out, primary = true } },
        })
    else
        ed:panel_set(S.dock, { header = title })
    end
end

-- The focused file's problem: its directory and its source (main.cpp or
-- main.py there). In a task.
local function problem(ed)
    local v = ed:focus()
    local file = v and ed:path(v)
    if file == nil then
        return nil, "the focused buffer has no file; open a problem's main.cpp or main.py"
    end
    local dir = path.parent(file)
    if path.name(dir) == "tests" then
        dir = path.parent(dir)
    end
    for _, name in ipairs({ "main.cpp", "main.py" }) do
        local p = path.join(dir, name)
        local found, refused = ed:fs_stat(p)
        if refused then
            return nil, refused
        end
        if found then
            return { dir = dir, source = p, lang = path.ext(p) }
        end
    end
    return nil, "no main.cpp or main.py in " .. dir
end

-- Compiles `p`: the command to run a test, or nil and the compiler's
-- words.
local function build(ed, p)
    if p.lang == "py" then
        return { "python3", p.source }
    end
    local bin = path.join(p.dir, "main")
    local r, err = ed:run({
        cmd = { "g++", "-O2", "-std=c++17", "-o", bin, p.source },
        cwd = p.dir,
        timeout_ms = COMPILE_MS,
    })
    if r == nil then
        return nil, err
    end
    if r.code ~= 0 then
        return nil, r.stderr ~= "" and r.stderr or r.stdout
    end
    return { bin }
end

local function first_lines(text, n)
    local out = {}
    for line in string.gmatch((text or "") .. "\n", "([^\n]*)\n") do
        if #out >= n then
            out[#out + 1] = "    ..."
            break
        end
        out[#out + 1] = "    " .. line
    end
    return table.concat(out, "\n")
end

local function test(ed)
    local p, err = problem(ed)
    if p == nil then
        show(ed, "no problem", err)
        return
    end
    local name = path.name(p.dir)
    show(ed, name .. ": compiling", "compiling " .. p.source .. " ...")
    local cmd, why = build(ed, p)
    if cmd == nil then
        show(ed, name .. ": CE", "CE  compilation failed\n\n" .. why)
        return
    end
    local tests_dir = path.join(p.dir, "tests")
    local entries = ed:fs_list(tests_dir) or {}
    local tests = judge.tests(entries)
    if #tests == 0 then
        show(ed, name .. ": no tests", "no tests in " .. tests_dir .. " (cp-add-test adds one)")
        return
    end
    local lines, passed = {}, 0
    for _, t in ipairs(tests) do
        local input = ed:fs_read(path.join(tests_dir, t .. ".in")) or ""
        local expected = ed:fs_read(path.join(tests_dir, t .. ".out"))
        local r, rerr = ed:run({ cmd = cmd, cwd = p.dir, stdin = input, timeout_ms = LIMIT_MS })
        if r == nil then
            lines[#lines + 1] = "test " .. t .. ": cannot run: " .. rerr
        else
            local verdict, at, want, got = judge.verdict(r, expected)
            if verdict == "AC" or verdict == "OK" then
                passed = passed + 1
            end
            local line = string.format("test %s: %s  %d ms", t, verdict, r.ms or 0)
            if verdict == "WA" then
                line = line
                    .. string.format("  (line %d)\n  expected:\n%s\n  got:\n%s", at, first_lines(expected, 10), first_lines(r.stdout, 10))
                    .. string.format("\n  first difference, line %d: expected %q, got %q", at, want or "", got or "")
            elseif verdict == "RE" then
                local how = r.signal and ("signal " .. r.signal) or ("exit " .. tostring(r.code))
                line = line .. "  (" .. how .. ")" .. (r.stderr ~= "" and ("\n" .. first_lines(r.stderr, 10)) or "")
            end
            lines[#lines + 1] = line
        end
    end
    local summary = passed .. "/" .. #tests .. " passed"
    show(ed, name .. ": " .. summary, table.concat(lines, "\n"))
    ed:notify("cp: " .. name .. ": " .. summary)
end

ed:command("cp-test", "Compile the focused problem and run its tests; verdicts in a dock", function(ed)
    ed:task(function(ed)
        local ok, err = pcall(test, ed)
        if not ok then
            show(ed, "error", tostring(err))
        end
    end)
end)

ed:command("cp-new", "Make a problem: ./problems/<name>/ with main.cpp or main.py and tests/", function(ed)
    ed:task(function(ed)
        local name = ed:input({ prompt = "Problem name: " })
        if name == nil or name == "" then
            return
        end
        if string.find(name, "[/%.]") then
            ed:notify("cp: a problem's name has no / or .")
            return
        end
        local lang = ed:input({ prompt = "Language (cpp or py): ", default = "cpp" })
        if lang ~= "cpp" and lang ~= "py" then
            ed:notify("cp: cpp or py")
            return
        end
        local dir = path.join(path.start(), "problems", name)
        local ok, err = ed:fs_mkdir(path.join(dir, "tests"))
        if not ok then
            ed:notify("cp: " .. err)
            return
        end
        local source = path.join(dir, "main." .. lang)
        if not ed:fs_stat(source) then
            ok, err = ed:fs_write(source, lang == "py" and judge.PY or judge.CPP)
            if not ok then
                ed:notify("cp: " .. err)
                return
            end
        end
        local opened, oerr = ed:open(source, { target = "here" })
        ed:notify(opened and ("cp: " .. name .. " made") or ("cp: " .. oerr))
    end)
end)

ed:command("cp-add-test", "Add a test to the focused problem and open its input and output", function(ed)
    ed:task(function(ed)
        local p, err = problem(ed)
        if p == nil then
            ed:notify("cp: " .. err)
            return
        end
        local tests_dir = path.join(p.dir, "tests")
        ed:fs_mkdir(tests_dir)
        local n = #judge.tests(ed:fs_list(tests_dir) or {}) + 1
        while ed:fs_stat(path.join(tests_dir, n .. ".in")) do
            n = n + 1
        end
        local input, output = path.join(tests_dir, n .. ".in"), path.join(tests_dir, n .. ".out")
        local ok, werr = ed:fs_write(input, "")
        if ok then
            ok, werr = ed:fs_write(output, "")
        end
        if not ok then
            ed:notify("cp: " .. werr)
            return
        end
        ed:open(input, { target = "here" })
        ed:open(output, { target = "vsplit" })
        ed:notify("cp: test " .. n .. " added")
    end)
end)

ed:command("cp-close", "Close the verdicts dock", function(ed)
    if dock_alive(ed) then
        pcall(ed.panel_close, ed, S.dock)
    end
    S.dock = nil
end)
