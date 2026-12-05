//! The owner's reviews of 12c (2026-11-29): the plugin host's and the
//! script API's part of the fixes.

use std::time::{Duration, Instant};

use dragon_core::{Context, Editor, Event, Range, Scope, Selection, Text, ViewId, parse_sequence};

use super::*;

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::single(Range::new(0, 1)))
        .unwrap();
    (ed, view)
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn host() -> Host {
    Host::new(Limits::default()).unwrap()
}

fn t(ed: &mut Editor) -> String {
    ed.run_named("t", &Context::default());
    ed.message().to_owned()
}

/// A chunk's helper: an error's message line.
const MSG: &str = r#"local function msg(e) return tostring(e):match("^runtime error: ([^\n]*)") or tostring(e) end"#;

// ---- A2: resource limits ----

#[test]
fn a_proposal_larger_than_the_memory_limit_is_refused_before_it_is_copied() {
    let (mut ed, v) = editor("abc");
    let mut h = Host::new(Limits {
        memory: 4 << 20,
        ..Limits::default()
    })
    .unwrap();
    h.load(
        &mut ed,
        "p",
        &format!(
            r#"local ed = ...
            {MSG}
            ed:command("t", "", function(ed)
                local v = ed:focus()
                local big = string.rep("x", 600 * 1024)
                local edits = {{}}
                for i = 1, 8 do
                    edits[#edits + 1] = 0
                    edits[#edits + 1] = 0
                    edits[#edits + 1] = big
                end
                local ok, why = pcall(ed.propose, ed, v, ed:revision(v), edits)
                ed:notify(tostring(ok) .. " " .. msg(why))
            end)"#
        ),
    )
    .unwrap();
    assert_eq!(
        t(&mut ed),
        "false propose: at most 4194304 bytes of text (plugin-memory-mib)"
    );
    assert_eq!(text(&ed, v), "abc");
}

#[test]
fn a_long_message_is_refused_before_it_is_copied() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        &format!(
            r#"local ed = ...
            {MSG}
            ed:command("t", "", function(ed)
                local ok, why = pcall(ed.notify, ed, string.rep("x", 70000))
                ed:notify(tostring(ok) .. " " .. msg(why))
            end)"#
        ),
    )
    .unwrap();
    assert_eq!(t(&mut ed), "false notify: at most 65536 bytes");
}

#[test]
fn hooks_share_one_budget_per_dispatch() {
    let (mut ed, v) = editor("abc");
    let mut h = Host::new(Limits {
        hook_budget: Duration::from_millis(30),
        ..Limits::default()
    })
    .unwrap();
    // Each hook marks that it started, then spins past any budget.
    for name in ["a", "b", "c"] {
        h.load(
            &mut ed,
            name,
            r#"local ed = ...
            ed:on("selection", function(ed)
                ed:state(ed:focus(), "started", true)
                local x = 0
                while true do x = x + 1 end
            end)"#,
        )
        .unwrap();
    }
    let started = Instant::now();
    press(&mut ed, "l");
    let took = started.elapsed();
    let ran = |name: &str| {
        ed.view_state(v, h.owner(name).unwrap(), "started")
            .is_some()
    };
    assert!(ran("a"), "the first hook runs");
    assert!(
        !ran("c"),
        "the dispatch's budget was spent before the third"
    );
    assert!(
        took < Duration::from_millis(75),
        "one dispatch's hooks took {took:?}: one budget for all of them"
    );
}

// ---- B2: a failed load dispatches no hooks ----

#[test]
fn a_plugin_that_fails_to_load_runs_none_of_its_hooks() {
    let (mut ed, v) = editor("abc");
    let mut h = host();
    let loaded = h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:on("document", function(ed)
            local v = ed:focus()
            ed:propose(v, ed:revision(v), { 0, 0, "H" })
        end)
        local v = ed:focus()
        ed:propose(v, ed:revision(v), { 0, 0, "x" })
        error("broken")"#,
    );
    assert!(loaded.is_err());
    assert!(!text(&ed, v).contains('H'), "{}", text(&ed, v));
}

// ---- B3: edits to a pane that is not focused redraw ----

#[test]
fn an_edit_to_an_unfocused_pane_asks_for_a_redraw() {
    let (mut ed, focused) = editor("abc");
    let doc = ed.open(Text::from("other"), None);
    let other = ed.open_view(doc).unwrap();
    ed.set_focus(focused).unwrap();
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("edit-other", "", function(ed, arg)
            for _, v in ipairs(ed:views()) do
                if v ~= ed:focus() then
                    if arg == "text" then
                        ed:propose(v, ed:revision(v), { 0, 0, "Z" })
                    else
                        ed:set_ranges(v, { 1, 2 })
                    end
                end
            end
        end)"#,
    )
    .unwrap();
    for arg in ["text", "selection"] {
        let fx = ed.run_named(
            "edit-other",
            &Context {
                arg: Some(arg),
                ..Context::default()
            },
        );
        assert!(fx.needs_redraw(), "{arg}: {fx:?}");
    }
    assert_eq!(text(&ed, other), "Zother");
}

// ---- B4: memory is released ----

#[test]
fn cleared_state_is_freed_by_the_frame_steps() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("fill", "", function(ed) ed:state(ed:focus(), "k", string.rep("x", 1024 * 1024)) end)
        ed:command("clear", "", function(ed) ed:clear_state(ed:focus(), "k") end)"#,
    )
    .unwrap();
    h.collect();
    let base = h.used_memory();
    ed.run_named("fill", &Context::default());
    assert!(h.used_memory() > base + 1_000_000);
    ed.run_named("clear", &Context::default());
    // Only what runs after each frame: incremental steps.
    for _ in 0..20_000 {
        h.gc_step();
        if h.used_memory() < base + 256 * 1024 {
            return;
        }
    }
    panic!("still {} bytes over the base", h.used_memory() - base);
}

#[test]
fn unload_frees_the_plugins_globals() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.collect();
    let base = h.used_memory();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ... big = string.rep("y", 2 * 1024 * 1024)"#,
    )
    .unwrap();
    assert!(h.used_memory() > base + 2_000_000);
    h.unload(&mut ed, "p");
    assert!(
        h.used_memory() < base + 256 * 1024,
        "{} bytes over the base after unload",
        h.used_memory() - base
    );
}

// ---- B5: integer options are exact ----

#[test]
fn integer_options_beyond_two_to_the_53_are_refused_not_rounded() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        &format!(
            r#"local ed = ...
            {MSG}
            ed:option({{ name = "big", doc = "", kind = "int", default = 0 }})
            ed:command("t", "", function(ed)
                local ok_set, why_set = pcall(ed.set, ed, "big", 2^53 + 2)
                local ok_get, why_get = pcall(ed.get, ed, "big")
                ed:notify(tostring(ok_set) .. " " .. msg(why_set) .. "|" .. tostring(ok_get) .. " " .. msg(why_get))
            end)"#
        ),
    )
    .unwrap();
    ed.set_option_text(Scope::Global, "big", "9007199254740993")
        .unwrap();
    assert_eq!(
        t(&mut ed),
        "false big: 9007199254740994 is past 2^53, which Luau numbers hold exactly|false big: 9007199254740993 is past 2^53, which Luau numbers hold exactly"
    );
}

// ---- B6: the primary selection ----

#[test]
fn primary_reads_the_primary_range() {
    let (mut ed, v) = editor("abcdef");
    ed.set_selection(
        v,
        Selection::new([Range::new(0, 1), Range::new(2, 3)], 1).unwrap(),
    )
    .unwrap();
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ... ed:command("t", "", function(ed) ed:notify(tostring(ed:primary(ed:focus()))) end)"#,
    )
    .unwrap();
    assert_eq!(t(&mut ed), "2");
}

// ---- B7: a plugin's markers, whatever its name ----

#[test]
fn a_plugin_named_like_a_built_in_namespace_can_mark() {
    let (mut ed, v) = editor("abcdef");
    let mut h = host();
    for name in ["mark", "compile", "notes"] {
        h.load(
            &mut ed,
            name,
            r#"local ed = ...
            ed:command("t", "", function(ed) ed:notify("marked " .. ed:mark(ed:focus(), { 0, 1 }, "ui.yank")) end)"#,
        )
        .unwrap();
        assert_eq!(t(&mut ed), "marked 1", "{name}");
        h.unload(&mut ed, name);
    }
    assert_eq!(ed.view_document(v).unwrap().1.markers().len(), 0);
}

// ---- C1: an override acts on the view its caller targeted ----

#[test]
fn an_override_that_only_runs_beneath_edits_the_targeted_view() {
    let (mut ed, focused) = editor("abc");
    let doc = ed.open(Text::from("xyz"), None);
    let target = ed.open_view(doc).unwrap();
    ed.set_selection(target, Selection::single(Range::new(0, 1)))
        .unwrap();
    ed.set_focus(focused).unwrap();
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:override("delete-selection", "", function(ed, arg, count)
            ed:run_beneath("delete-selection", arg, count)
        end)"#,
    )
    .unwrap();
    ed.run_named(
        "delete-selection",
        &Context {
            view: Some(target),
            ..Context::default()
        },
    );
    assert_eq!(text(&ed, target), "yz", "the targeted view");
    assert_eq!(text(&ed, focused), "abc", "not the focused one");
}

// ---- C4: a closed view is refused ----

#[test]
fn a_closed_view_is_refused_by_every_method() {
    let (mut ed, keep) = editor("abc");
    let doc = ed.open(Text::from("xyz"), None);
    let gone = ed.open_view(doc).unwrap();
    ed.set_focus(gone).unwrap();
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        &format!(
            r#"local ed = ...
            {MSG}
            local held
            ed:command("hold", "", function(ed) held = ed:focus() end)
            ed:command("t", "", function(ed)
                local out = {{}}
                for _, call in ipairs({{
                    function() ed:set_mode(held, "insert") end,
                    function() return ed:get("tab-width", held) end,
                    function() ed:set("tab-width", 3, held) end,
                    function() return ed:mode_of(held) end,
                }}) do
                    local ok, why = pcall(call)
                    out[#out + 1] = tostring(ok) .. " " .. (ok and "" or msg(why))
                end
                ed:notify(table.concat(out, "|"))
            end)"#
        ),
    )
    .unwrap();
    ed.run_named("hold", &Context::default());
    ed.close_view(gone).unwrap();
    ed.set_focus(keep).unwrap();
    assert_eq!(
        t(&mut ed),
        "false no such view|false no such view|false no such view|false no such view"
    );
}

// ---- C5: a removed mode is still named in a queued event ----

#[test]
fn a_mode_event_names_a_mode_removed_before_delivery() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "watch",
        r#"local ed = ...
        local seen = {}
        ed:on("mode", function(_, events)
            for _, e in ipairs(events) do seen[#seen + 1] = tostring(e.mode) end
        end)
        ed:command("t", "", function(ed) ed:notify(table.concat(seen, ",")) end)"#,
    )
    .unwrap();
    h.load(
        &mut ed,
        "passing",
        r#"local ed = ...
        ed:mode("brief")
        ed:command("in-and-out", "", function(ed)
            ed:set_mode(ed:focus(), "brief")
            ed:unload()
        end)"#,
    )
    .unwrap();
    ed.run_named("in-and-out", &Context::default());
    assert_eq!(t(&mut ed), "brief,normal");
}

// ---- C6: counts are whole ----

#[test]
fn a_fractional_count_is_refused() {
    let (mut ed, v) = editor("abcdef");
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        &format!(
            r#"local ed = ...
            {MSG}
            ed:command("t", "", function(ed)
                local ok, why = pcall(ed.run, ed, "move-char-right", nil, 2.5)
                ed:notify(tostring(ok) .. " " .. msg(why))
            end)"#
        ),
    )
    .unwrap();
    assert_eq!(t(&mut ed), "false counts are whole numbers");
    assert_eq!(
        ed.selection(v).unwrap().primary().head(),
        1,
        "nothing moved"
    );
}

// ---- W2: a stale proposal is stale, whatever its offsets ----

#[test]
fn a_stale_proposal_past_a_shrunk_document_is_stale() {
    let (mut ed, v) = editor("abcdef");
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        local old
        ed:command("note", "", function(ed) old = ed:revision(ed:focus()) end)
        ed:command("t", "", function(ed)
            local r, why = ed:propose(ed:focus(), old, { 5, 6, "Z" })
            ed:notify(tostring(r) .. " " .. tostring(why))
        end)"#,
    )
    .unwrap();
    ed.run_named("note", &Context::default());
    ed.set_selection(v, Selection::single(Range::new(0, 4)))
        .unwrap();
    ed.run_named("delete-selection", &Context::default());
    assert_eq!(text(&ed, v), "ef");
    assert_eq!(t(&mut ed), "nil stale");
}

// ---- B1: config entries naming a plugin's registrations ----

#[test]
fn config_entries_for_a_plugin_apply_when_it_loads_and_survive_its_reload() {
    let (mut ed, _) = editor("abc");
    ed.load_config(
        "config.toml",
        Some("[options]\np-level = 7\n[keys.normal]\nQ = \"p-say\"\n"),
    );
    assert_eq!(ed.config_errors().len(), 2, "nothing to bind them to yet");
    let source = r#"local ed = ...
        ed:option({ name = "p-level", doc = "", kind = "int", min = 0, max = 9, default = 1 })
        ed:command("p-say", "", function(ed) ed:notify("level " .. ed:get("p-level")) end)"#;
    let mut h = host();
    h.load(&mut ed, "p", source).unwrap();
    assert_eq!(ed.config_errors(), [], "resolved once p registered them");
    press(&mut ed, "Q");
    assert_eq!(ed.message(), "level 7");
    h.reload(&mut ed, "p", source).unwrap();
    ed.notify("");
    press(&mut ed, "Q");
    assert_eq!(
        ed.message(),
        "level 7",
        "the key and the value survive a reload"
    );
}

// ---- B8: every API error has the documented form ----

#[test]
fn the_documented_matcher_reads_every_api_error() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("t", "", function(ed)
            local out = {}
            for _, call in ipairs({
                function() return ed:text(ed:focus(), 0, 99) end,
                function() ed:set_ranges(ed:focus(), { 0, 99 }) end,
                function() ed:command("bad name", "", function() end) end,
            }) do
                local ok, e = pcall(call)
                out[#out + 1] = tostring(not ok and tostring(e):match("^runtime error: ([^\n]*)") ~= nil)
            end
            ed:notify(table.concat(out, ","))
        end)"#,
    )
    .unwrap();
    assert_eq!(t(&mut ed), "true,true,true");
}

// ---- W1: one object per view, for its life ----

#[test]
fn a_view_is_one_object_and_the_cache_stays_bounded() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        local from_event
        ed:on("selection", function(ed, events) from_event = events[1].view end)
        ed:command("t", "", function(ed)
            ed:notify(tostring(rawequal(ed:focus(), ed:focus())) .. " "
                .. tostring(rawequal(from_event, ed:focus())))
        end)"#,
    )
    .unwrap();
    press(&mut ed, "l");
    assert_eq!(t(&mut ed), "true true");
    // A thousand views opened and closed leave the cache small.
    let doc = ed.view_document(ed.focus().unwrap()).unwrap().0.doc();
    for _ in 0..1000 {
        let v = ed.open_view(doc).unwrap();
        ed.set_focus(v).unwrap();
        ed.run_named("t", &Context::default());
        ed.close_view(v).unwrap();
    }
    let cache: mlua::Table = h.lua().named_registry_value("dragon.views").unwrap();
    let entries = cache.pairs::<mlua::Value, mlua::Value>().count();
    assert!(entries < 64, "{entries} cached views for 1 open");
}
