-- Options, languages and templates of the CP plugin (Stage 13e port of
-- cptui's Greed plugin; the same names, under `:set cp-...`).

local M = {}

function M.define(ed)
    ed:option({ name = "cp-workspace", kind = "string", default = "~/cp", max_len = 4096, doc = "Shared cptui workspace" })
    ed:option({ name = "cp-port", kind = "int", default = 27121, min = 1, max = 65535, doc = "Local Competitive Companion/browser-extension receiver port" })
    ed:option({ name = "cp-open-on-receive", kind = "bool", default = true, doc = "Open the first received problem (never compiles or runs it)" })
    ed:option({ name = "cp-source", kind = "string", default = "main.cpp", max_len = 255, doc = "New problem source filename" })
    ed:option({ name = "cp-import-language", kind = "choice", choices = { "auto", "cpp", "py" }, default = "auto", doc = "New problem language (auto: as cp-source)" })
    ed:option({ name = "cp-template", kind = "string", default = "", max_len = 4096, doc = "Template path for cp-source; empty uses the bundled one for its language" })
    ed:option({ name = "cp-timeout", kind = "int", default = 2000, min = 1, max = 600000, doc = "Default testcase time limit in milliseconds" })
    ed:option({ name = "cp-timeout-percent", kind = "int", default = 150, min = 100, max = 10000, doc = "Test timeout allowance, in percent of the time limit" })
    ed:option({ name = "cp-output-limit", kind = "int", default = 1048576, min = 1, max = 16777216, doc = "Maximum bytes kept per output stream" })
end

function M.get(ed, name)
    return ed:get("cp-" .. name)
end

-- `p` with `~` and a relative path resolved.
function M.resolve(p)
    if p == "~" then
        return path.home()
    end
    if string.sub(p, 1, 2) == "~/" then
        return path.join(path.home(), string.sub(p, 3))
    end
    if string.sub(p, 1, 1) ~= "/" then
        return path.join(path.start(), p)
    end
    return p
end

function M.workspace(ed)
    return M.resolve(M.get(ed, "workspace"))
end

-- Where compiled binaries go (never beside the source), as cptui's.
function M.bin_dir()
    return path.join(path.home(), ".cache/cptui/bin")
end

M.language_labels = { cpp = "C++", py = "Python 3" }

function M.extension(source)
    return string.match(source, "%.([^./]+)$")
end

function M.source_for(ed, ext)
    local source = M.get(ed, "source")
    assert(source ~= "" and not string.find(source, "[/\\]") and source ~= "." and source ~= "..", "cp-source must be a filename")
    if ext and M.extension(source) ~= ext then
        return "main." .. ext
    end
    return source
end

M.templates = {
    cpp = [[#include <bits/stdc++.h>
using namespace std;

using ll = long long;

void solve() {
    int n;
    cin >> n;
    cout << n << "\n";
}

int main() {
    ios::sync_with_stdio(false);
    cin.tie(nullptr);

    int t = 1;
    // cin >> t;

    while (t--) {
        solve();
    }

    return 0;
}
]],
    py = [[def inp():
    return [int(i) for i in input().split()]
]],
}

-- The text a new `source` starts with, in a task: the custom template for
-- cp-source's language, else the bundled one, else empty.
function M.template_text(ed, source)
    local ext = M.extension(source)
    local custom = M.get(ed, "template")
    if custom ~= "" and ext == M.extension(M.get(ed, "source")) then
        local text = ed:fs_read(M.resolve(custom))
        if text then
            return text
        end
    end
    return M.templates[ext] or ""
end

-- Compiler and runner arguments; $(FNAME) source, $(BIN) binary, $(DIR)
-- the problem's folder.
M.languages = {
    cpp = { compile = { "g++", "-std=c++23", "-O2", "-Wall", "-Wextra", "-Wshadow", "-DLOCAL", "$(FNAME)", "-o", "$(BIN)" }, run = { "$(BIN)" } },
    c = { compile = { "gcc", "-std=c17", "-O2", "-Wall", "-DLOCAL", "$(FNAME)", "-o", "$(BIN)", "-lm" }, run = { "$(BIN)" } },
    rs = { compile = { "rustc", "-O", "--edition", "2021", "$(FNAME)", "-o", "$(BIN)" }, run = { "$(BIN)" } },
    py = { run = { "python3", "$(FNAME)" } },
    java = { compile = { "javac", "-d", "$(BIN).d", "$(FNAME)" }, run = { "java", "-cp", "$(BIN).d", "Main" } },
}

-- A file's language for a preview's highlights (the names Dragon knows).
M.preview_language = { cpp = "cpp", cc = "cpp", cxx = "cpp", c = "c", h = "c", py = "python", rs = "rust" }

return M
