-- Formatters by language, and the edits a format makes: pure functions,
-- no editor calls (Stage 13e D2).

local M = {}

-- A file's language from its extension, where the editor knows none.
local BY_EXT = {
    lua = "lua", py = "python", pyi = "python", rs = "rust", go = "go",
    c = "c", h = "c", cpp = "cpp", cc = "cpp", cxx = "cpp", hpp = "cpp", hh = "cpp",
    zig = "zig", sh = "sh", bash = "bash", fish = "fish",
    js = "javascript", mjs = "javascript", cjs = "javascript", jsx = "javascriptreact",
    ts = "typescript", mts = "typescript", cts = "typescript", tsx = "typescriptreact",
    json = "json", jsonc = "jsonc", css = "css", html = "html", htm = "html",
    md = "markdown", markdown = "markdown", yaml = "yaml", yml = "yaml", toml = "toml",
}

-- The language to format `file` as: the editor's name for it, else by
-- its extension.
function M.language(name, ext)
    if name ~= nil then
        return name
    end
    return ext and BY_EXT[string.lower(ext)]
end

local function fixed(...)
    local cmd = { ... }
    return function()
        return cmd
    end
end

local function prettier(file)
    return { "prettier", "--stdin-filepath", file }
end
local function prettierd(file)
    return { "prettierd", file }
end
local function biome(file)
    return { "biome", "format", "--stdin-file-path=" .. file }
end
-- clang-format's style when no .clang-format applies: LLVM with the
-- editor's indent (`opts.indent_width`, `opts.indent_tabs`, from
-- `ed:indent`), so a format writes what the editor types (DECISIONS 165).
-- It goes in `--style`: clang-format 23 takes only a style's name in
-- `--fallback-style`, and refuses the file otherwise.
function M.clang_style(opts)
    local width = math.floor(tonumber(opts and opts.indent_width) or 4)
    local tabs = opts ~= nil and opts.indent_tabs == true
    return string.format(
        "{BasedOnStyle: LLVM, IndentWidth: %d, TabWidth: %d, UseTab: %s}",
        width,
        width,
        tabs and "ForIndentation" or "Never"
    )
end

-- The command that prints the style clang-format would use for `file`,
-- with `fallback` where no .clang-format applies.
function M.clang_probe(file, fallback)
    return {
        "clang-format",
        "--dump-config",
        "--assume-filename=" .. file,
        "--style=file",
        "--fallback-style=" .. fallback,
    }
end

-- Whether a printed style turns formatting off.
function M.clang_disabled(config)
    return string.find(config, "\nDisableFormat:%s*true") ~= nil
        or string.find(config, "^DisableFormat:%s*true") ~= nil
end

-- `opts.clang_config`: false when no .clang-format applies (the editor's
-- style is used), else the project's file (`--style=file`).
local function clang(file, opts)
    if opts ~= nil and opts.clang_config == false then
        return { "clang-format", "--assume-filename=" .. file, "--style=" .. M.clang_style(opts) }
    end
    return { "clang-format", "--assume-filename=" .. file, "--style=file" }
end
local function shfmt(file)
    return { "shfmt", "-filename", file }
end

local WEB = { { biome, prettierd, prettier } }
local PRETTIER = { { prettierd, prettier } }

-- Each language's steps, run in order on the text; each step is a list
-- of alternatives, the first found on PATH used. A step none of whose
-- programs is found is skipped.
M.BY_LANGUAGE = {
    lua = { { fixed("stylua", "-") } },
    python = {
        { function(file)
            -- Imports sorted (conform.nvim's ruff_organize_imports): lint
            -- findings exit 0 (owner, 2026-11-30: it passed a flag ruff
            -- does not have, `--force-exit-zero`).
            return { "ruff", "check", "--fix", "--force-exclude", "--select", "I", "--exit-zero", "--no-cache", "--stdin-filename", file, "-" }
        end },
        { function(file)
            return { "ruff", "format", "--force-exclude", "--stdin-filename", file, "-" }
        end },
    },
    rust = { { function(_, opts)
        return { "rustfmt", "--emit", "stdout", "--edition", opts.rust_edition }
    end } },
    go = { { fixed("goimports") }, { fixed("gofmt") } },
    c = { { clang } },
    cpp = { { clang } },
    zig = { { fixed("zig", "fmt", "--stdin") } },
    sh = { { shfmt } },
    bash = { { shfmt } },
    fish = { { fixed("fish_indent") } },
    javascript = WEB,
    typescript = WEB,
    javascriptreact = WEB,
    typescriptreact = WEB,
    json = WEB,
    jsonc = WEB,
    css = PRETTIER,
    html = PRETTIER,
    markdown = PRETTIER,
    yaml = PRETTIER,
    toml = { { fixed("taplo", "fmt", "-") } },
}

-- Byte offsets of each line's start in `s` (1-based list, line 0 first).
local function line_starts(s)
    local starts = { 0 }
    local at = 1
    while true do
        local nl = string.find(s, "\n", at, true)
        if nl == nil then
            return starts
        end
        starts[#starts + 1] = nl
        at = nl + 1
    end
end

-- The one edit `{from, to, text}` that turns `old` into `new`: their
-- common whole lines at the start and at the end are left alone (so a
-- cursor there stays); nil when they are equal.
function M.minimal_edit(old, new)
    if old == new then
        return nil
    end
    local a, b = line_starts(old), line_starts(new)
    -- Common terminated lines at the start.
    local p = 0
    while p + 1 < #a and p + 1 < #b do
        if string.sub(old, a[p + 1] + 1, a[p + 2]) ~= string.sub(new, b[p + 1] + 1, b[p + 2]) then
            break
        end
        p += 1
    end
    local from = a[p + 1]
    -- The common bytes at the end, after `from` in both.
    local i, j = #old, #new
    while i > from and j > from and string.byte(old, i) == string.byte(new, j) do
        i -= 1
        j -= 1
    end
    -- Out to a line start: just after a newline, or the end.
    while i < #old and string.sub(old, i, i) ~= "\n" and i > from do
        i += 1
        j += 1
    end
    return { from, i, string.sub(new, from + 1, j) }
end

-- UTF-16 code units `units` into `line` (a string): its byte offset.
local function utf16_to_byte(line, units)
    local seen = 0
    for pos, cp in utf8.codes(line) do
        if seen >= units then
            return pos - 1
        end
        seen += cp >= 0x10000 and 2 or 1
    end
    return #line
end

-- `text` with a language server's TextEdits applied (positions in
-- UTF-16, as servers send by default): the new text, or nil and why.
function M.apply_lsp(text, edits)
    local starts = line_starts(text)
    local function offset(pos)
        local l = pos.line + 1
        if l > #starts then
            return #text
        end
        local s = starts[l]
        -- The line without its terminator: a column past its end is its
        -- end (as the protocol says), never the next line's start.
        local e = starts[l + 1] and starts[l + 1] - 1 or #text
        local line = string.sub(text, s + 1, e)
        line = string.gsub(line, "\r$", "")
        return s + utf16_to_byte(line, pos.character)
    end
    local list = {}
    for i, e in ipairs(edits) do
        list[#list + 1] = { offset(e.range.start), offset(e.range["end"]), e.newText or "", i }
    end
    -- By start, and edits at one start in the order the server gave them
    -- (`table.sort` is not stable).
    table.sort(list, function(x, y)
        if x[1] ~= y[1] then
            return x[1] < y[1]
        end
        return x[4] < y[4]
    end)
    local out, at = {}, 0
    for _, e in ipairs(list) do
        if e[1] < at then
            return nil, "the language server's edits overlap"
        end
        out[#out + 1] = string.sub(text, at + 1, e[1])
        out[#out + 1] = e[3]
        at = e[2]
    end
    out[#out + 1] = string.sub(text, at + 1)
    return table.concat(out)
end

-- What a Cargo.toml says of the edition (owner 2026-12-02: rustfmt told
-- 2021 rejected a 2024 crate's let chains): `package` (it has one), its
-- `edition`, whether it `inherits` the workspace's, and the
-- `[workspace.package]` edition. Lines, not TOML: enough for these keys.
function M.cargo_edition(text)
    local out = { package = false }
    local section = nil
    for line in string.gmatch(text, "[^\n]+") do
        line = string.gsub(line, "%s+#.*$", "")
        local name = string.match(line, "^%s*%[%s*([^%]]-)%s*%]")
        if name then
            section = name
            out.package = out.package or name == "package"
        else
            local value = string.match(line, "^%s*edition%s*=%s*[\"']([^\"']+)[\"']")
            local inherits = string.match(line, "^%s*edition%.workspace%s*=%s*true")
                or string.match(line, "^%s*edition%s*=%s*{%s*workspace%s*=%s*true")
            if section == "package" then
                out.edition = out.edition or value
                out.inherits = out.inherits or inherits ~= nil
            elseif section == "workspace.package" then
                out.workspace_edition = out.workspace_edition or value
            end
        end
    end
    return out
end

return M
