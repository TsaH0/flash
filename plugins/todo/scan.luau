-- The TODO, FIXME and NOTE words of a text, without the editor: the
-- tests and the plugin share it.

local M = {}

-- Word -> theme scope.
M.WORDS = {
    TODO = "ui.todo",
    FIXME = "ui.todo.fixme",
    NOTE = "ui.todo.note",
}

-- Each word in `line`, in order: {word, from, to} (1-based bytes, `to`
-- taking a ":" right after it). A word inside a longer one (TODOS,
-- MYNOTE) is not one.
function M.words(line)
    local out = {}
    local at = 1
    while true do
        local s, e, word = string.find(line, "%f[%w_]([A-Z]+)%f[^%w_]", at)
        if s == nil then
            break
        end
        if M.WORDS[word] then
            if string.sub(line, e + 1, e + 1) == ":" then
                e += 1
            end
            out[#out + 1] = { word, s, e }
        end
        at = e + 1
    end
    return out
end

return M
