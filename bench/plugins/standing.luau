-- Stage 12b, measurement M7 (plan Task 6): a plugin left loaded while
-- typing. A hook on every document and selection event, and a command.
-- Load with `dragon --plugin bench/plugins/standing.luau`.
local ed = ...
local seen = 0
ed:on("document,selection", function(_, batch)
    seen = seen + #batch
end)
ed:command("standing-count", "", function(ed)
    ed:notify("events seen: " .. seen)
end)
