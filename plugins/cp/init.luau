-- Competitive programming (Stage 13e: a port of the owner's cptui Greed
-- plugin, on the same ~/cp workspace as cptui and its Neovim plugin):
-- Competitive Companion receiver, compile and judge, a results view,
-- editable testcases, problem navigation, fetched solutions with OCR.
-- Keys under space c p (toggle-comments is space m in Dragon's keymap).

local ed = ...
local config = require("./config")
local storage = require("./storage")
local receiver = require("./receiver")
local runner = require("./runner")
local ui = require("./ui")

config.define(ed)
ui.setup(ed)

local M = { cache = {}, last = nil, pending = nil }

local HELP = [[Competitive programming (cptui's workspace, ~/cp by default)

space c p i  start the Competitive Companion receiver (127.0.0.1, cp-port 27121)
space c p x  stop it      space c p ?  its status
space c p r  save, compile and run all tests (also space t)
space c p t  run one test (asks its number)
space c p v  show the results      space c p k  stop the run
space c p c  attach tests to the open .cpp or .py without moving it
space c p a  add a test   space c p e / d / y  edit / delete / duplicate one
space c p o  pick a problem        space c p n / p  next / previous problem
space c p l  C++ or Python 3       space c p u  the problem's page
space c p s  pick a fetched solution             space c p h  this help

Results: r run the selected test, R run all, j/k select, a/e/d/y,
o accept the output as expected, q or esc close.
Testcase editor: C-s save, C-q (q in normal mode) save and close,
C-tab (tab in normal mode) switch fields, :cp-cancel close unsaved.

Grants (config.toml):
  [plugins.cp]
  allow = ["fs.read:~/cp", "fs.write:~/cp", "open:~/cp", "save",
           "fs.read:~/.cache/cptui", "fs.write:~/.cache/cptui",
           "run:~/.cache/cptui/bin/", "run:g++", "run:python3",
           "net:api.mistral.ai", "secret:mistral"]
  (and run:gcc / run:rustc / run:javac / run:java for those, run:xdg-open
  to open pages; [secrets] mistral = { env = "MISTRAL_API_KEY" } for OCR)
]]

-- Runs `fn(ed, arg, count)` in a task; an error is the message.
local function task(fn)
    return function(ed, arg, count)
        ed:task(function(ed)
            local ok, err = pcall(fn, ed, arg, count)
            if not ok then
                -- Without the module and line an assert puts first.
                local text = string.gsub(tostring(err), "^[%w_./]+:%d+: ", "")
                ed:notify("cp: " .. text)
            end
        end)
    end
end

local normal -- defined below; normalize paths before hashing them
local function linked_dir(ed, file)
    return config.workspace(ed) .. "/.dragon-files/" .. hash.sha256(normal(file))
end

-- The problem directory `file` belongs to, or nil. A C++/Python file is
-- the problem's only when it is that problem's source: cptui can make a
-- directory such as ~/cp itself a problem for main.cpp, and ~/cp/main.py
-- beside it must not run main.cpp (owner's report, 2026-12-02).
local function problem_dir_of(ed, file)
    local dir = storage.find_problem_dir(ed, file)
    if dir and config.language_labels[config.extension(file)] then
        local raw = storage.read(ed, dir .. "/.cptui/problem.toml")
        local source = raw and storage.decode_meta(raw).source
        if not source or normal(dir .. "/" .. source) ~= normal(file) then
            return nil
        end
    end
    return dir
end

-- The problem the focused pane is in (or shows), else the last one used.
-- In a task.
local function current(ed)
    local v = ed:focus()
    local shown = v and ui.problem_of(ed, v)
    local dir = shown and shown.dir
    local file = v and ed:path(v)
    local linked = shown and shown.linked
    if not dir and file then
        local candidate = linked_dir(ed, file)
        if storage.exists(ed, candidate .. "/.cptui/problem.toml") then
            dir, linked = candidate, normal(file)
        else
            dir = problem_dir_of(ed, file)
            assert(dir or not config.language_labels[config.extension(file)], "Use cp-convert on this file first")
        end
    end
    dir = dir or M.last
    assert(dir, "Not inside a CP problem: cp-receive, cp-open or cp-new first")
    local fresh = assert(storage.load_problem(ed, dir), "Problem metadata is missing")
    local old = M.cache[dir] or shown
    fresh.linked = linked or (old and old.linked)
    if old and old.meta.source == fresh.meta.source then
        for i, tc in ipairs(fresh.tests) do
            local previous = old.tests[i]
            if previous and previous.input == tc.input and previous.expected == tc.expected then
                tc.result = previous.result
            end
        end
        fresh.compile_error = old.compile_error
    end
    M.cache[dir], M.last = fresh, dir
    return fresh
end

local function index(ed, problem, arg)
    local v = ed:focus()
    -- A given argument must be a number (review of 13e: `cp-delete two`
    -- fell back to the selected testcase).
    local value
    if arg ~= nil then
        value = tonumber(arg)
    else
        value = (v and ui.selected(ed, v)) or 1
    end
    assert(value and value == math.floor(value) and value > 0 and problem.tests[value], "Enter a valid testcase number")
    return value
end

local function mutable(problem)
    assert(not runner.running[problem.dir], "Tests are running; cp-stop before editing testcases")
end

local function open_file(ed, p)
    local ok, err = ed:open(p, { target = "here" })
    assert(ok, err)
end

receiver.on_problem = function(ed, dir, meta)
    M.last = dir
    open_file(ed, dir .. "/" .. meta.source)
end

-- `p` absolute, without `.` and `..` parts: a view's path is kept as it
-- was opened (`main.cpp`, `./main.cpp`, `../A/main.cpp`; review of 13e).
normal = function(p)
    if string.sub(p, 1, 1) == "\0" then
        return p
    end
    local parts = {}
    for part in string.gmatch(config.resolve(p), "[^/]+") do
        if part == ".." then
            table.remove(parts)
        elseif part ~= "." then
            parts[#parts + 1] = part
        end
    end
    return "/" .. table.concat(parts, "/")
end

-- The view showing file `p`, if one does (a modified one first).
local function view_of(ed, p)
    p = normal(p)
    local found = nil
    for _, v in ipairs(ed:views()) do
        local q = ed:path(v)
        if q ~= nil and normal(q) == p then
            if ed:modified(v) then
                return v
            end
            found = found or v
        end
    end
    return found
end

local function start_run(ed, p, indices)
    ui.open(ed, p)
    ed:task(function(ed)
        runner.run(ed, p, indices, function(problem)
            ui.refresh(ed, problem)
        end)
    end)
end

local actions = {}

function actions.convert(ed)
    local v = ed:focus()
    local file = v and ed:path(v)
    local ext = file and config.extension(file)
    assert(ext and config.language_labels[ext], "Open a named .cpp or .py file first")
    -- Preserve ordinary cptui problems. External files need no filesystem
    -- grant: conversion uses the editor path, and runs use its open buffer.
    local dir = linked_dir(ed, file)
    if not storage.exists(ed, dir .. "/.cptui/problem.toml") then
        local ok, existing = pcall(problem_dir_of, ed, file)
        if ok and existing then
            M.last = existing
            ed:notify("cp: already a CP problem; use cp-add")
            return
        end
        local name = storage.basename(file)
        storage.save_meta(ed, dir, { id = storage.problem_id(name), name = name, source = "main." .. ext, status = "Unopened" })
    end
    M.last = dir
    ed:notify("cp: tests attached to " .. storage.basename(file) .. "; use cp-add")
end

function actions.receive(ed, arg)
    local action = arg or "start"
    if action == "stop" then
        receiver.stop(ed)
    elseif action == "status" then
        ed:notify(receiver.alive and ("cp: receiving on port " .. tostring(receiver.port)) or ("cp: " .. receiver.status))
    elseif action == "start" then
        receiver.start(ed)
    else
        error("usage: cp-receive [start|stop|status]", 0)
    end
end

function actions.run(ed, arg)
    local p = current(ed)
    local indices = {}
    if arg then
        indices = { index(ed, p, arg) }
    else
        for i = 1, #p.tests do
            indices[#indices + 1] = i
        end
    end
    assert(#indices > 0, "No testcases; cp-add first")
    assert(p.meta.interactive ~= true, "Interactive problems need an interactor; sample stdin runs are not supported")
    assert(next(runner.running) == nil, "Tests are already running; cp-stop first")
    if p.linked then
        local original = assert(view_of(ed, p.linked), "Reopen the original file before running tests")
        -- Stage precisely the current editor revision in the granted workspace;
        -- never rewrite or relocate the user's original source.
        storage.write(ed, p.dir .. "/main." .. config.extension(p.linked), ed:text(original, 0, ed:len(original)))
        start_run(ed, p, indices)
        return
    end
    -- The source saved first; the run starts once it is (its `saved`).
    local v = view_of(ed, p.dir .. "/" .. p.meta.source)
    if v and ed:modified(v) then
        -- Its revision: a save of a later text (the user's own, after this
        -- one failed) does not start this run (review of 13e).
        M.pending = { buffer = ed:buffer_of(v), view = v, revision = ed:revision(v), problem = p, indices = indices }
        ed:run("save", nil, nil, v)
        return
    end
    start_run(ed, p, indices)
end

ed:on("save", function(ed, events)
    local pend = M.pending
    if pend == nil then
        return
    end
    for _, e in ipairs(events) do
        if e.kind == "saved" and e.buffer == pend.buffer then
            M.pending = nil
            local ok, revision = pcall(ed.revision, ed, pend.view)
            if ok and revision == pend.revision then
                start_run(ed, pend.problem, pend.indices)
            end
            return
        end
    end
end)

function actions.show(ed)
    ui.open(ed, current(ed))
end

function actions.add(ed)
    local p = current(ed)
    mutable(p)
    ui.edit(ed, p, nil)
end

function actions.edit(ed, arg)
    local p = current(ed)
    mutable(p)
    ui.edit(ed, p, index(ed, p, arg))
end

function actions.delete(ed, arg)
    local p = current(ed)
    mutable(p)
    local i = index(ed, p, arg)
    if not ed:confirm("Delete testcase " .. i .. "?") then
        return
    end
    table.remove(p.tests, i)
    storage.save_tests(ed, p.dir, p.tests)
    ui.refresh(ed, p)
end

function actions.duplicate(ed, arg)
    local p = current(ed)
    mutable(p)
    local tc = p.tests[index(ed, p, arg)]
    p.tests[#p.tests + 1] = { input = tc.input, expected = tc.expected, kind = "custom" }
    storage.save_tests(ed, p.dir, p.tests)
    ui.refresh(ed, p)
end

function actions.stop(ed)
    if next(runner.running) == nil then
        ed:notify("cp: no tests are running")
        return
    end
    runner.stop(ed)
    ed:notify("cp: stopping tests")
end

function actions.open(ed)
    local v = ed:focus()
    -- Only to list the open problem's contest first: a file outside the
    -- workspace (no grant to look there) just sorts nothing first.
    local ok, here = pcall(storage.find_problem_dir, ed, v and ed:path(v))
    local parent = ok and here and storage.dirname(here)
    local items = {}
    for _, p in ipairs(storage.list_problems(ed)) do
        items[#items + 1] = { text = p.meta.name, detail = p.dir, dir = p.dir, source = p.meta.source }
    end
    assert(#items > 0, "No problems in " .. config.workspace(ed) .. " yet: cp-receive, or cp-new <name>")
    if parent then
        table.sort(items, function(a, b)
            local x, y = storage.dirname(a.dir) == parent, storage.dirname(b.dir) == parent
            if x ~= y then
                return x
            end
            return a.dir < b.dir
        end)
    end
    local item = ed:pick({ title = "CP problems", items = items })
    if item then
        M.last = item.dir
        open_file(ed, item.dir .. "/" .. item.source)
    end
end

function actions.new(ed, arg)
    local name = arg or ed:input({ prompt = "problem name: " })
    if name == nil or name == "" then
        return
    end
    local dir, meta = storage.create_problem(ed, { name = name, tests = {} })
    M.last = dir
    open_file(ed, dir .. "/" .. meta.source)
end

function actions.language(ed, arg)
    local v = ed:focus()
    local shown = v and ui.problem_of(ed, v)
    local file = v and ed:path(v)
    assert(not (shown and shown.linked) and not (file and storage.exists(ed, linked_dir(ed, file) .. "/.cptui/problem.toml")), "An attached problem uses the original file's language")
    local dir = shown and shown.dir or storage.find_problem_dir(ed, file)
    local ext = arg
    if ext == nil then
        local item = ed:pick({
            title = dir and "Problem language" or "Language for new problems (this session)",
            items = { { text = "C++", value = "cpp" }, { text = "Python 3", value = "py" } },
        })
        if item == nil then
            return
        end
        ext = item.value
    end
    local label = config.language_labels[ext]
    assert(label, "usage: cp-language [cpp|py]")
    if not dir then
        ed:set("cp-import-language", ext)
        ed:notify("cp: new problems will use " .. label .. " in this session")
        return
    end
    local p = assert(storage.load_problem(ed, dir), "Problem metadata is missing")
    mutable(p)
    local previous = p.meta.source
    local source = config.extension(previous) == ext and previous or config.source_for(ed, ext)
    local file = storage.ensure_source(ed, dir, source)
    if source ~= previous then
        p.meta.source = source
        storage.save_meta(ed, dir, p.meta)
        M.cache[dir] = p
        ui.refresh(ed, p)
    end
    M.last = dir
    open_file(ed, file)
end

local function navigate(ed, step, arg)
    local p = current(ed)
    local count = tonumber(arg or "1")
    assert(count and count >= 1 and count == math.floor(count), "Enter a positive step count")
    local problems = storage.contest_problems(ed, p.dir)
    for i, other in ipairs(problems) do
        if other.dir == p.dir then
            local target = problems[math.max(1, math.min(#problems, i + step * count))]
            M.last = target.dir
            open_file(ed, target.dir .. "/" .. target.meta.source)
            return
        end
    end
end

function actions.next(ed, arg)
    navigate(ed, 1, arg)
end

function actions.prev(ed, arg)
    navigate(ed, -1, arg)
end

function actions.url(ed)
    local url = current(ed).meta.url
    assert(url and url ~= "", "No problem URL saved")
    if ed:granted("run:xdg-open") then
        local r, why = ed:run({ cmd = { "xdg-open", url } })
        ed:notify(r and ("cp: opened " .. url) or ("cp: " .. tostring(why)))
    else
        ed:notify(url .. "  (allow run:xdg-open to open it)")
    end
end

function actions.solutions(ed)
    local p = current(ed)
    local dir = p.dir .. "/solutions"
    local items = {}
    for _, entry in ipairs(ed:fs_list(dir) or {}) do
        local name = entry.name
        if entry.kind ~= "dir" and not string.match(name, "%.png$") and not string.match(name, "%.jpg$") and not string.match(name, "%.webp$") then
            local text = ed:fs_read(entry.path, { max_bytes = 32000 })
            items[#items + 1] = {
                text = name,
                path = entry.path,
                preview = text or "",
                language = config.preview_language[config.extension(name) or ""],
            }
        end
    end
    assert(#items > 0, "No fetched solutions yet: cp-receive, then the browser extension's Fetch top solutions")
    local item = ed:pick({ title = "CP solutions", items = items })
    if item then
        open_file(ed, item.path)
    end
end

function actions.help(ed)
    ui.show_help(ed, HELP)
end

local DOCS = {
    receive = "Start/stop the localhost Competitive Companion and browser-extension receiver",
    run = "Save the source, compile and run all tests, or one numbered testcase",
    show = "Show the testcase results",
    add = "Add a custom testcase",
    edit = "Edit a testcase",
    delete = "Delete a testcase (asks first)",
    duplicate = "Duplicate a testcase",
    stop = "Stop the current compile/run",
    open = "Pick an imported problem",
    convert = "Attach testcases to the current C++ or Python file in place",
    new = "Make a problem in the workspace by name (no receiver needed)",
    next = "Next problem of the contest",
    prev = "Previous problem of the contest",
    language = "Choose C++ or Python 3 for the problem, or for new imports",
    url = "Open the problem's page",
    solutions = "Pick a fetched solution",
    help = "CP plugin help",
}

for name, action in pairs(actions) do
    ed:command("cp-" .. name, DOCS[name], task(action))
end

ed:command("cp", "Competitive programming: cp <receive|run|show|add|edit|delete|duplicate|stop|open|new|convert|next|prev|language|url|solutions|help> [argument]", function(ed, arg)
    local words = string.split(arg or "help", " ")
    local name = words[1] ~= "" and words[1] or "help"
    local rest = #words > 1 and table.concat(words, " ", 2) or nil
    local action = actions[name]
    if action == nil then
        ed:notify("cp: unknown action " .. name)
        return
    end
    task(action)(ed, rest)
end)

-- The results view's, the editor's and the help's keys.
ed:command("cp-run-selected", "Run the testcase the results view selects", task(function(ed)
    actions.run(ed, tostring(index(ed, current(ed), nil)))
end))
ed:command("cp-result-next", "Select the next testcase in the results view", function(ed)
    ui.move(ed, 1)
end)
ed:command("cp-result-prev", "Select the previous testcase in the results view", function(ed)
    ui.move(ed, -1)
end)
ed:command("cp-close-results", "Close the CP results view", function(ed)
    ui.close(ed)
end)
ed:command("cp-help-close", "Close the CP help", function(ed)
    ui.close_help(ed)
end)
ed:command("cp-test-save", "Save the testcase being edited", task(function(ed)
    ui.save_editor(ed)
end))
ed:command("cp-test-close", "Save the testcase being edited and close the editor", task(function(ed)
    ui.save_editor(ed)
    ui.close_editor(ed)
end))
ed:command("cp-test-switch", "Switch between the testcase editor's input and expected output", function(ed)
    ui.switch_editor(ed)
end)
ed:command("cp-cancel", "Close the testcase editor without saving", function(ed)
    ui.close_editor(ed)
end)
ed:command("cp-accept-output", "Take the selected testcase's output as its expected output", task(function(ed)
    local p = current(ed)
    mutable(p)
    local i = index(ed, p, nil)
    local result = p.tests[i].result
    assert(result and result.stdout ~= nil and result.verdict ~= "RUNNING", "No finished output to accept")
    assert(result.verdict == "AC" or result.verdict == "WA" or result.verdict == "DONE", "Cannot accept failed or timed-out output")
    assert(not result.output_truncated, "Output was truncated; cannot use a partial preview as expected output")
    p.tests[i].expected = result.stdout
    result.verdict = "AC"
    storage.save_tests(ed, p.dir, p.tests)
    ui.refresh(ed, p)
end))

-- Numbered actions ask for the testcase.
for _, name in ipairs({ "run", "edit", "delete", "duplicate" }) do
    ed:command("cp-prompt-" .. name, "Ask for a testcase number to " .. name, task(function(ed)
        local p = current(ed)
        local answer = ed:input({ prompt = "CP " .. name .. " testcase #" })
        if answer == nil then
            return
        end
        answer = string.match(answer, "^%s*(.-)%s*$")
        assert(string.match(answer, "^%d+$"), "Enter a valid testcase number")
        actions[name](ed, tostring(index(ed, p, answer)))
    end))
end
ed:command("cp-receiver-stop", "Stop the Competitive Companion receiver", function(ed)
    receiver.stop(ed)
end)
ed:command("cp-receiver-status", "Check the Competitive Companion receiver", function(ed)
    actions.receive(ed, "status")
end)

-- Stage 13b's names, kept.
ed:command("cp-test", "Save, compile and run all tests (as cp-run)", task(actions.run))
ed:command("cp-close", "Close the CP results view (as cp-close-results)", function(ed)
    ui.close(ed)
end)
ed:command("cp-add-test", "Add a custom testcase (as cp-add)", task(actions.add))

ui.bind(ed)
