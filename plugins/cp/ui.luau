-- The results view and the testcase editor (Stage 13e port of cptui's):
-- floats over plugin buffers, with keys of their own.

local storage = require("./storage")

local M = {}

local RESULT_KEYS = "r run test  R run all  j/k select  a add  e edit  d delete  y duplicate  o accept output  q/esc close"
local EDIT_KEYS = "C-s save   C-q (or q in normal mode) save & close   C-tab switch   :cp-cancel close without saving"

function M.setup(ed)
    M.results = { buf = ed:buffer({ name = "cp://results", read_only = true }), panel = nil, problem = nil, index = 1 }
    M.editor = {
        input = ed:buffer({ name = "cp://input" }),
        expected = ed:buffer({ name = "cp://expected" }),
        panel = nil,
    }
    M.help = { buf = ed:buffer({ name = "cp://help", read_only = true }), panel = nil }
end

local function alive(ed, panel)
    return panel ~= nil and (pcall(ed.panel_pane, ed, panel, 1))
end
M.alive = alive

local function preview(text)
    text = text or ""
    if #text > 16000 then
        return string.sub(text, 1, 16000) .. "\n… (preview truncated)"
    end
    return text
end

-- The problem the results view or the editor in view `v` shows, if any.
function M.problem_of(ed, v)
    local ok, b = pcall(ed.buffer_of, ed, v)
    if not ok then
        return nil
    end
    if b == M.results.buf then
        return M.results.problem
    end
    if b == M.editor.input or b == M.editor.expected then
        return M.editor.problem
    end
    return nil
end

-- The testcase the results view selects, if it is in view `v`.
function M.selected(ed, v)
    local ok, b = pcall(ed.buffer_of, ed, v)
    if ok and b == M.results.buf then
        return M.results.index
    end
    return nil
end

local function render(ed)
    local o = M.results
    local p = o.problem
    if p == nil then
        return
    end
    o.index = math.max(1, math.min(o.index, #p.tests))
    local lines = { p.meta.name or p.meta.id, "" }
    if p.compiling then
        lines[#lines + 1] = "Compiling…"
    end
    for i, tc in ipairs(p.tests) do
        local result = tc.result or {}
        lines[#lines + 1] = string.format("%s %d  %-9s %s%s", i == o.index and ">" or " ", i, result.verdict or "—",
            tc.kind or "sample", result.elapsed_ms and ("  " .. result.elapsed_ms .. " ms") or "")
    end
    if #p.tests == 0 then
        lines[#lines + 1] = "No tests yet; press a to add one."
    end
    if p.compile_error then
        lines[#lines + 1] = "\nCOMPILE ERROR\n" .. preview(p.compile_error)
    end
    local tc = p.tests[o.index]
    if tc then
        lines[#lines + 1] = "\nINPUT #" .. o.index .. "\n" .. preview(tc.input)
        lines[#lines + 1] = "\nEXPECTED\n" .. preview(tc.expected)
        lines[#lines + 1] = "\nOUTPUT\n" .. preview(tc.result and tc.result.stdout)
        lines[#lines + 1] = "\nSTDERR\n" .. preview(tc.result and tc.result.stderr)
    end
    ed:set_text(o.buf, table.concat(lines, "\n") .. "\n")
    if alive(ed, o.panel) then
        -- The cursor on the selected row (tests start on line 2 or 3).
        local v = ed:panel_pane(o.panel, 1)
        local row = 1 + (p.compiling and 1 or 0) + o.index
        local ok, spans = pcall(ed.line_spans, ed, v, { row })
        if ok then
            ed:set_ranges(v, { spans[1], spans[1] })
        end
    end
end

function M.refresh(ed, problem)
    if M.results.problem and M.results.problem.dir == problem.dir then
        M.results.problem = problem
        render(ed)
    end
end

function M.open(ed, problem)
    local o = M.results
    if o.problem == nil or o.problem.dir ~= problem.dir then
        o.index = 1
    end
    o.problem = problem
    render(ed)
    if alive(ed, o.panel) then
        ed:panel_set(o.panel, { title = "CP: " .. (problem.meta.name or problem.meta.id) })
        ed:panel_focus(o.panel, 1)
        return
    end
    o.panel = ed:panel({
        kind = "float",
        title = "CP: " .. (problem.meta.name or problem.meta.id),
        footer = RESULT_KEYS,
        panes = { { buffer = o.buf } },
        focus = 1,
    })
    render(ed)
end

function M.close(ed)
    if alive(ed, M.results.panel) then
        ed:panel_close(M.results.panel)
    end
    M.results.panel = nil
end

function M.move(ed, delta)
    local o = M.results
    if o.problem then
        o.index = math.max(1, math.min(#o.problem.tests, o.index + delta))
        render(ed)
    end
end

local function signature(tests)
    local data = {}
    for _, tc in ipairs(tests) do
        data[#data + 1] = { input = tc.input, expected = tc.expected, kind = tc.kind }
    end
    return hash.sha256(json.encode(data))
end

local function pane_text(ed, i)
    local v = ed:panel_pane(M.editor.panel, i)
    return ed:text(v, 0, ed:len(v))
end

-- Saves the testcase being edited, in a task; refused when the tests
-- changed on disk meanwhile.
function M.save_editor(ed)
    local o = M.editor
    assert(o.problem and alive(ed, o.panel), "No testcase editor open")
    local tests = storage.load_tests(ed, o.problem.dir)
    assert(signature(tests) == o.signature, "Tests changed on disk while editing; cp-cancel and reopen to avoid overwriting them")
    local index = o.index or #tests + 1
    local previous = tests[index]
    tests[index] = { input = pane_text(ed, 1), expected = pane_text(ed, 2), kind = previous and previous.kind or "custom" }
    storage.save_tests(ed, o.problem.dir, tests)
    o.index = index
    o.signature = signature(tests)
    o.problem.tests = tests
    M.refresh(ed, o.problem)
    ed:notify("cp: saved testcase " .. index)
end

function M.close_editor(ed)
    if alive(ed, M.editor.panel) then
        ed:panel_close(M.editor.panel)
    end
    M.editor.panel, M.editor.problem = nil, nil
end

function M.switch_editor(ed)
    local o = M.editor
    if not alive(ed, o.panel) then
        return
    end
    local v = ed:focus()
    local first = ed:panel_pane(o.panel, 1)
    local mode = v and ed:mode_of(v) or "normal"
    local i = v == first and 2 or 1
    ed:panel_focus(o.panel, i)
    -- Typing goes on in the other field.
    ed:set_mode(ed:panel_pane(o.panel, i), mode)
end

-- Opens the editor on testcase `index` of `problem` (nil: a new one), in a
-- task.
function M.edit(ed, problem, index)
    local tc = index and assert(problem.tests[index], "No such testcase") or { input = "", expected = "" }
    local o = M.editor
    M.close_editor(ed)
    ed:set_text(o.input, tc.input)
    ed:set_text(o.expected, tc.expected)
    o.problem, o.index = problem, index
    o.signature = signature(storage.load_tests(ed, problem.dir))
    o.panel = ed:panel({
        kind = "float",
        title = "CP testcase " .. (index and ("#" .. index) or "(new)") .. ": input | expected",
        footer = EDIT_KEYS,
        panes = { { buffer = o.input, width = "50%" }, { buffer = o.expected } },
        focus = 1,
    })
    ed:set_mode(ed:panel_pane(o.panel, 1), "insert")
end

function M.show_help(ed, text)
    ed:set_text(M.help.buf, text)
    if not alive(ed, M.help.panel) then
        M.help.panel = ed:panel({ kind = "float", title = "Competitive programming", footer = "q/esc close", panes = { { buffer = M.help.buf } }, focus = 1 })
    end
end

function M.close_help(ed)
    if alive(ed, M.help.panel) then
        ed:panel_close(M.help.panel)
    end
    M.help.panel = nil
end

function M.bind(ed)
    ed:bind_local(M.results.buf, "normal", {
        r = "cp-run-selected", R = "cp-run", j = "cp-result-next", k = "cp-result-prev",
        down = "cp-result-next", up = "cp-result-prev",
        a = "cp-add", e = "cp-edit", d = "cp-delete", y = "cp-duplicate", o = "cp-accept-output",
        q = "cp-close-results", esc = "cp-close-results",
    })
    for _, b in ipairs({ M.editor.input, M.editor.expected }) do
        for _, mode in ipairs({ "normal", "insert" }) do
            ed:bind_local(b, mode, { ["C-s"] = "cp-test-save", ["C-q"] = "cp-test-close", ["C-tab"] = "cp-test-switch" })
        end
        ed:bind_local(b, "normal", { ["C-s"] = "cp-test-save", ["C-q"] = "cp-test-close", ["C-tab"] = "cp-test-switch", q = "cp-test-close", tab = "cp-test-switch" })
    end
    ed:bind_local(M.help.buf, "normal", { q = "cp-help-close", esc = "cp-help-close" })
end

return M
