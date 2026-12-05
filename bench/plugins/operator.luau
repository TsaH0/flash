-- Stage 12b, the Stage 13 gate prototype (plan Task 7): Vim-style
-- operator-pending composition and `.` repeat, written as a plugin.
--
-- In normal mode `d`, `c` and `y` (with an optional count before them)
-- enter an `operator` mode; there `w`, `e` or `b` names the motion and
-- the operator runs: the native motion selects (with the count), then
-- the native delete, change or yank acts on the selection, as Dragon's own
-- `w d` does. `esc` leaves without acting. `.` repeats the last operator
-- with its motion and count (a count before `.` replaces it).
--
-- Load with `dragon --plugin bench/plugins/operator.luau`.
local ed = ...

local motions = {
    w = "move-next-word-start",
    e = "move-next-word-end",
    b = "move-prev-word-start",
}
local operators = {
    d = "delete-selection",
    c = "change-selection",
    y = "copy",
}

local pending = nil -- { op = "d", count = n } while in operator mode
local last = nil -- { op = "d", motion = "w", count = n }

local function apply(ed, op, motion, count)
    ed:run(motions[motion], nil, count)
    ed:run(operators[op])
end

ed:mode("operator")

for op in pairs(operators) do
    ed:command("operator-" .. op, "", function(ed, _, count)
        pending = { op = op, count = count }
        ed:set_mode(ed:focus(), "operator")
    end)
end

for motion in pairs(motions) do
    ed:command("operator-motion-" .. motion, "", function(ed, _, count)
        local p = pending
        pending = nil
        ed:set_mode(ed:focus(), "normal")
        if p == nil then
            return
        end
        local n = (p.count or 1) * (count or 1)
        last = { op = p.op, motion = motion, count = n }
        apply(ed, p.op, motion, n)
    end)
end

ed:command("operator-cancel", "", function(ed)
    pending = nil
    ed:set_mode(ed:focus(), "normal")
end)

ed:command("operator-repeat", "", function(ed, _, count)
    if last ~= nil then
        apply(ed, last.op, last.motion, count or last.count)
    end
end)

ed:bind("normal", {
    d = "operator-d",
    c = "operator-c",
    y = "operator-y",
    ["."] = "operator-repeat",
})
ed:bind("operator", {
    w = "operator-motion-w",
    e = "operator-motion-e",
    b = "operator-motion-b",
    esc = "operator-cancel",
})
