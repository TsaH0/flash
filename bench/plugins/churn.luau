-- Stage 12b, measurement M5 (plan Task 6): garbage at a steady rate. On
-- every document and selection event it reads the selection and keeps a
-- small table in a ring of 64, so older tables become garbage for the
-- collector while keys are typed.
local ed = ...
local ring, at = {}, 0
ed:on("document,selection", function(ed, batch)
    local v = ed:focus()
    if v == nil then return end
    at = at % 64 + 1
    ring[at] = { revision = ed:revision(v), events = #batch, ranges = ed:ranges(v) }
end)
