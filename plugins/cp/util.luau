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

-- `s` (standard base64; whitespace ignored) as bytes, or nil if it is not
-- base64.
function M.base64_decode(s)
    s = string.gsub(s or "", "%s", "")
    if #s % 4 ~= 0 then
        return nil
    end
    local out = table.create(#s // 4 * 3)
    for i = 1, #s, 4 do
        local n, pad = 0, 0
        for j = 0, 3 do
            local c = string.byte(s, i + j)
            local v
            if c == 61 then -- "="
                v, pad = 0, pad + 1
            else
                v = DECODE[c]
                if v == nil or pad > 0 then
                    return nil
                end
            end
            n = n * 64 + v
        end
        local a, b, c = n // 65536, (n // 256) % 256, n % 256
        out[#out + 1] = string.char(a)
        if pad < 2 then
            out[#out + 1] = string.char(b)
        end
        if pad < 1 then
            out[#out + 1] = string.char(c)
        end
    end
    return table.concat(out)
end

return M
