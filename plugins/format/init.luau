-- Formatting (Stage 13e D2), as the owner's conform setup: a formatter by
-- language, reading the text on stdin and writing it on stdout, or the
-- language server's formatting when none is on PATH. `space l f` formats;
-- every save formats first (`format-on-save`), except JSON unless
-- `format-json-on-save` is set. A format is one undo step.

local ed = ...
local F = require("./formatters")

ed:option({ name = "format-on-save", doc = "Format a file before saving it (the format plugin)", kind = "bool", default = true })
ed:option({ name = "format-json-on-save", doc = "Also format JSON and JSONC on save", kind = "bool", default = false })
ed:option({ name = "format-rust-edition", doc = "The Rust edition rustfmt formats for when no Cargo.toml says", kind = "string", default = "2021", max_len = 8 })

-- A formatter's time, as conform's on save.
local TIMEOUT_MS = 1000
-- The largest buffer formatted (`ed:text` reads at most 1 MiB).
local MAX_BYTES = 1024 * 1024

local function alive(ed, v)
    return (pcall(ed.revision, ed, v))
end

-- The primary range's two ends as {line, column}, to put back after the
-- format.
local function cursor(ed, v)
    local r = ed:ranges(v)
    local lines = ed:lines(v, { r[1], r[2] })
    local spans = ed:line_spans(v, lines)
    return { { lines[1], r[1] - spans[1] }, { lines[2], r[2] - spans[3] } }
end

-- Offset of (line, col), clamped into the line, on a character boundary.
local function offset(ed, v, line, col)
    line = math.min(line, ed:line_count(v) - 1)
    local spans = ed:line_spans(v, { line })
    local start = spans[1]
    local text = ed:text(v, start, spans[2])
    col = math.min(col, #text)
    while col > 0 and col < #text and bit32.band(string.byte(text, col + 1), 0xC0) == 0x80 do
        col -= 1
    end
    return start + col
end

local function put_back(ed, v, ends)
    ed:set_ranges(v, { offset(ed, v, ends[1][1], ends[1][2]), offset(ed, v, ends[2][1], ends[2][2]) })
end

-- `steps` run on `text`: the new text, or nil and why; why is "none"
-- when no step's program is on PATH.
local function run_steps(ed, steps, text, file, opts)
    local ran = false
    for _, step in ipairs(steps) do
        for _, make in ipairs(step) do
            local cmd = make(file, opts)
            -- A formatted text is about as long as its input: output past
            -- four times that (or 1 MiB) is cut, and refused below.
            local cap = math.max(4 * #text, 1024 * 1024)
            local r, why = ed:run({ cmd = cmd, stdin = text, cwd = opts.cwd, timeout_ms = TIMEOUT_MS, max_output = cap })
            if r == nil then
                if not string.find(why, "not found on PATH", 1, true) then
                    return nil, why
                end
            elseif r.timed_out then
                return nil, cmd[1] .. ": timed out after " .. TIMEOUT_MS .. " ms"
            elseif r.truncated then
                -- Never a prefix of the text in its place (review of 13e).
                return nil, cmd[1] .. ": its output was cut at " .. cap .. " bytes"
            elseif r.code ~= 0 then
                local err = string.match(r.stderr, "[^\n]+") or ("exit " .. tostring(r.code))
                return nil, cmd[1] .. ": " .. err
            else
                text = r.stdout
                ran = true
                break
            end
        end
    end
    if not ran then
        return nil, "none"
    end
    return text
end

-- Whether a .clang-format applies to `file`: true, false, or nil when
-- clang-format cannot say. It is asked for the style it would use with
-- no fallback: one that formats is a project's file. Formatting turned
-- off is no file, or a project's file turning it off; asked again with
-- the LLVM fallback, only the first changes.
local function clang_config(ed, file, opts)
    local function disabled(fallback)
        local r = ed:run({
            cmd = F.clang_probe(file, fallback),
            stdin = "",
            cwd = opts.cwd,
            timeout_ms = TIMEOUT_MS,
            max_output = 1024 * 1024,
        })
        if r == nil or r.timed_out or r.truncated or r.code ~= 0 then
            return nil
        end
        return F.clang_disabled(r.stdout)
    end
    local none = disabled("none")
    if none == nil or not none then
        return none ~= nil or nil
    end
    return disabled("LLVM")
end

-- The language server's formatting of `text`, or nil and why.
local function lsp_format(ed, v, text)
    -- The editor's own indent level, so the server writes what Flash types
    -- (DECISIONS 165).
    local width, tabs = ed:indent(v)
    local r, why = ed:lsp_request(v, "textDocument/formatting", {
        options = { tabSize = width, insertSpaces = not tabs },
    })
    if r == nil then
        return nil, why
    end
    if r == json.null or type(r) ~= "table" then
        return text
    end
    return F.apply_lsp(text, r)
end

-- The edition of the crate `file` is in, as cargo fmt gives rustfmt: the
-- nearest Cargo.toml with a [package] (its workspace's edition if it
-- inherits it; 2015 if it says none), within the start directory (the
-- plugin's `fs.read:.`). nil when none says. In a task.
-- Whether `dir` is `start` or inside it (`start` may be `/`, after
-- `:cd /`: its prefix is not `//`).
local function under(dir, start)
    if start == "/" then
        return string.sub(dir, 1, 1) == "/"
    end
    return dir == start or string.sub(dir, 1, #start + 1) == start .. "/"
end

-- The newest edition: taken when a crate inherits its workspace's but the
-- workspace's Cargo.toml is out of reach (above the start directory, as
-- after `:cd` into a member). It parses every older edition's code, where
-- 2021 rejects 2024's let chains (review of DECISIONS 171).
local NEWEST_EDITION = "2024"

local function rust_edition(ed, file)
    local start = path.start()
    -- `flash src/a.rs`: a view's path is kept as it was opened.
    if file and string.sub(file, 1, 1) ~= "/" then
        file = path.join(start, file)
    end
    local dir = file and path.parent(file)
    local inherit = false
    while dir and under(dir, start) do
        local text = ed:fs_read(path.join(dir, "Cargo.toml"), { max_bytes = 256 * 1024 })
        if text then
            local c = F.cargo_edition(text)
            if inherit or not c.package then
                if inherit and c.workspace_edition then
                    return c.workspace_edition
                end
            elseif c.edition then
                return c.edition
            elseif c.inherits then
                if c.workspace_edition then
                    return c.workspace_edition
                end
                inherit = true
            else
                return "2015"
            end
        end
        local up = path.parent(dir)
        if up == nil or up == dir then
            break
        end
        dir = up
    end
    if inherit then
        return NEWEST_EDITION
    end
    return nil
end

-- Formats view `v`'s buffer, in a task. Returns true, or false and why
-- (nil why: nothing formats it, said only when asked).
local function format_view(ed, v)
    -- A buffer another plugin saves in another form (a notebook's cells,
    -- saved as its JSON): its text is not what the file's name says, and
    -- a formatter told that name reads it as the file's form and fails.
    if ed:saves_claimed(v) then
        return false, "format: a plugin writes this buffer's saves in another form; not formatted"
    end
    local file = ed:path(v)
    local lang = F.language(ed:language(v), file and path.ext(file))
    local steps = lang and F.BY_LANGUAGE[lang]
    local len = ed:len(v)
    if len > MAX_BYTES then
        return false, "format: over 1 MiB, not formatted"
    end
    local rev = ed:revision(v)
    local text = ed:text(v, 0, len)
    local width, tabs = ed:indent(v)
    local opts = {
        rust_edition = ed:get("format-rust-edition"),
        cwd = nil,
        -- What the editor indents this buffer with (DECISIONS 165).
        indent_width = width,
        indent_tabs = tabs,
    }
    local start = path.start()
    if file and under(file, start) and file ~= start then
        opts.cwd = path.parent(file)
    end
    local new, why
    local name = file or ("stdin." .. (lang or "txt"))
    if lang == "rust" then
        opts.rust_edition = rust_edition(ed, file) or opts.rust_edition
    end
    if lang == "c" or lang == "cpp" then
        opts.clang_config = clang_config(ed, name, opts)
    end
    if steps then
        new, why = run_steps(ed, steps, text, name, opts)
    end
    if not steps or why == "none" then
        local lsp, lwhy = lsp_format(ed, v, text)
        if lsp == nil then
            if steps then
                return false, "format: no " .. lang .. " formatter on PATH (" .. tostring(lwhy) .. ")"
            end
            return false, nil
        end
        new = lsp
    elseif new == nil then
        return false, "format: " .. why
    end
    if not alive(ed, v) then
        return false, nil
    end
    local edit = F.minimal_edit(text, new)
    if edit == nil then
        return true
    end
    local ends = cursor(ed, v)
    local done = ed:propose(v, rev, edit)
    if done == nil then
        return false, "format: the buffer changed while formatting; not formatted"
    end
    put_back(ed, v, ends)
    return true
end

ed:command("format", "Format the buffer with its language's formatter (or its language server)", function(ed)
    local v = ed:focus()
    if v == nil then
        return
    end
    ed:task(function(ed)
        local ok, why = format_view(ed, v)
        if not ok then
            ed:notify(why or "format: nothing formats this buffer")
        end
    end)
end)

ed:command("format-toggle", "Turn format on save on or off", function(ed)
    local on = not ed:get("format-on-save")
    ed:set("format-on-save", on)
    ed:notify("format on save " .. (on and "on" or "off"))
end)

-- Whether saving view `v` formats it first.
local function formats_on_save(ed, v)
    if not ed:get("format-on-save", v) or ed:path(v) == nil or ed:saves_claimed(v) then
        return false
    end
    local file = ed:path(v)
    local lang = F.language(ed:language(v), path.ext(file))
    if (lang == "json" or lang == "jsonc") and not ed:get("format-json-on-save", v) then
        return false
    end
    -- A language with no formatter saves at once (its language server's
    -- formatting is `space l f`'s): a save is not made to wait for
    -- nothing (Stage 13e).
    return lang ~= nil and F.BY_LANGUAGE[lang] ~= nil
end

-- Without the `save` grant the plugin may not save at all, so it leaves
-- saving alone (format on save is then off; `space l f` still formats).
if not ed:granted("save") then
    return
end

-- Every save (`:w`, `:wq`, `space w`) comes here: formatted in a task,
-- then saved by running `save` again on that view with `pass` set, which
-- runs the save beneath at once (as this plugin, with its `save` grant). A failed or stale format saves the text
-- as it is, and says why.
ed:override("save", "Format the file (format on save), then save it", function(ed, arg, count)
    local v = ed:target()
    -- Passed on as it came, as its caller: a save-as (`:w path`) is never
    -- formatted, so it asks about an existing file as it always does. A
    -- plugin's save is passed on too, as that plugin: format's own `save`
    -- grant never saves for a plugin that has none (review of 13e).
    if v == nil or arg ~= nil or ed:state(v, "pass") or ed:caller() ~= nil or not formats_on_save(ed, v) then
        ed:run_beneath("save")
        return
    end
    ed:task(function(ed)
        local _, why = format_view(ed, v)
        if not alive(ed, v) then
            return
        end
        ed:state(v, "pass", true)
        ed:run("save", nil, count, v)
        ed:clear_state(v, "pass")
        if why then
            ed:toast(why, { ms = 5000 })
        end
    end)
end)
