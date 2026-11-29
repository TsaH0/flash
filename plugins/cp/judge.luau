-- Verdicts: pure functions, no editor calls.

local M = {}

-- `text` with trailing blanks on each line and trailing empty lines gone.
function M.normalize(text)
    local lines = {}
    for line in string.gmatch((text or "") .. "\n", "([^\n]*)\n") do
        lines[#lines + 1] = (string.gsub(line, "[ \t\r]+$", ""))
    end
    while #lines > 0 and lines[#lines] == "" do
        table.remove(lines)
    end
    return lines
end

-- AC, WA, TLE or RE for a run `r` (ed:run's result) against `expected`
-- (nil: no expected output, so only TLE and RE are judged); and the first
-- line that differs.
function M.verdict(r, expected)
    if r.timed_out then
        return "TLE"
    end
    if r.code ~= 0 then
        return "RE"
    end
    if expected == nil then
        return "OK"
    end
    local got, want = M.normalize(r.stdout), M.normalize(expected)
    local n = math.max(#got, #want)
    for i = 1, n do
        if got[i] ~= want[i] then
            return "WA", i, want[i], got[i]
        end
    end
    return "AC"
end

-- The test numbers of `entries` (from fs_list of tests/): those with a
-- `.in`, sorted by number then name.
function M.tests(entries)
    local list = {}
    for _, e in ipairs(entries) do
        local base = string.match(e.name, "^(.+)%.in$")
        if base and e.kind == "file" then
            list[#list + 1] = base
        end
    end
    table.sort(list, function(a, b)
        local na, nb = tonumber(a), tonumber(b)
        if na and nb then
            return na < nb
        end
        return a < b
    end)
    return list
end

M.CPP = [[#include <bits/stdc++.h>
using namespace std;

int main() {
    ios::sync_with_stdio(false);
    cin.tie(nullptr);

    return 0;
}
]]

M.PY = [[import sys


def main():
    data = sys.stdin.read().split()


main()
]]

return M
