-- Small pure helpers of the CP plugin (Stage 13e port of cptui).

local M = {}

function M.trim(s)
    return (string.gsub(string.gsub(s or "", "^%s+", ""), "%s+$", ""))
end

local B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/"
local DECODE = {}
for i = 1, #B64 do
    DECODE[string.byte(B64, i)] = i - 1
end

-- Groups decoded between two `pause()` calls (about 192 KiB of output).
local GROUPS_PER_PAUSE = 65536

-- `s` (standard base64; whitespace ignored) as bytes, or nil if it is not
-- base64. Decoded into a byte buffer (review of 13e: one table slot per
-- byte took 16 bytes each, a 1 MB image the whole plugin heap); `pause`,
-- if given, is called between chunks, so a task can wait there and a
-- large image does not run past one resume's budget.
function M.base64_decode(s, pause)
    s = string.gsub(s or "", "%s", "")
    local n = #s
    if n % 4 ~= 0 then
        return nil
    end
    if n == 0 then
        return ""
    end
    local pad = 0
    if string.byte(s, n) == 61 then
        pad = string.byte(s, n - 1) == 61 and 2 or 1
    end
    local out = buffer.create(n // 4 * 3 - pad)
    local o = 0
    local groups = 0
    for i = 1, n, 4 do
        local c1, c2, c3, c4 = string.byte(s, i, i + 3)
        local last = i + 3 == n
        local a, b = DECODE[c1], DECODE[c2]
        local c = (last and pad >= 2) and 0 or DECODE[c3]
        local d = (last and pad >= 1) and 0 or DECODE[c4]
        if a == nil or b == nil or c == nil or d == nil then
            return nil
        end
        local v = a * 262144 + b * 4096 + c * 64 + d
        buffer.writeu8(out, o, v // 65536)
        if not last or pad < 2 then
            buffer.writeu8(out, o + 1, (v // 256) % 256)
        end
        if not last or pad < 1 then
            buffer.writeu8(out, o + 2, v % 256)
        end
        o += 3
        groups += 1
        if pause and groups % GROUPS_PER_PAUSE == 0 then
            pause()
        end
    end
    return buffer.tostring(out)
end

return M
