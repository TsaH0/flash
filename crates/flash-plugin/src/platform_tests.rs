//! Stage 13a: the plugin platform (`docs/superpowers/plans/2026-11-29-stage-13a-plugin-core-and-explorer.md`).

use std::time::{Duration, Instant};

use flash_core::{Context, Editor, Event, Range, Selection, Text, ViewId, parse_sequence};

use super::*;

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::single(Range::new(0, 1)))
        .unwrap();
    (ed, view)
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn run(ed: &mut Editor, name: &str) -> String {
    ed.run_named(name, &Context::default());
    ed.message().to_owned()
}

// ---- Task 1 ----

#[test]
fn hooks_of_one_round_share_one_frozen_table() {
    let (mut ed, _) = editor("abcdef");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "a",
        r#"local ed = ...
        ed:on("selection", function(ed, events) A = events end)
        ed:on("selection", function(ed, events) B = events end)
        ed:command("same", "", function(ed)
            ed:notify(tostring(rawequal(A, B)) .. " " .. tostring(table.isfrozen(A))
                .. " " .. tostring(table.isfrozen(A[1])))
        end)
        ed:command("poke", "", function(ed)
            local ok = pcall(function() A[1].kind = "x" end)
            ed:notify(ok and "writable" or "frozen")
        end)"#,
    )
    .unwrap();
    press(&mut ed, "l");
    assert_eq!(run(&mut ed, "same"), "true true true");
    assert_eq!(run(&mut ed, "poke"), "frozen");
    // A later round builds its own table.
    h.load(
        &mut ed,
        "b",
        r#"local ed = ...
        ed:on("selection", function(ed, events) LAST = events end)
        ed:command("fresh", "", function(ed) ed:notify(tostring(LAST ~= nil)) end)"#,
    )
    .unwrap();
    press(&mut ed, "l");
    assert_eq!(run(&mut ed, "fresh"), "true");
}

#[test]
fn a_runaway_loop_still_stops_near_its_budget() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits {
        command_budget: Duration::from_millis(20),
        ..Limits::default()
    })
    .unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("spin", "", function(ed) while true do end end)"#,
    )
    .unwrap();
    let t = Instant::now();
    ed.run_named("spin", &Context::default());
    let took = t.elapsed();
    assert_eq!(h.take_error(), Some(PluginError::Interrupted));
    assert!(took < Duration::from_millis(30), "{took:?}");
}

#[test]
fn a_hook_filter_is_matched_before_the_vm() {
    let (mut ed, a) = editor("abcdef");
    let doc = ed.view_document(a).unwrap().0.doc();
    let b = ed.open_view(doc).unwrap();
    ed.set_focus(a).unwrap();
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        local mine = ed:focus()
        N, M = 0, 0
        ed:on("selection", { pane = mine }, function(ed, events) N = N + #events end)
        ed:on("selection", { mode = "insert" }, function(ed, events) M = M + 1 end)
        ed:command("tally", "", function(ed) ed:notify(N .. " " .. M) end)"#,
    )
    .unwrap();
    press(&mut ed, "l");
    assert_eq!(run(&mut ed, "tally"), "1 0");
    ed.set_focus(b).unwrap();
    press(&mut ed, "l");
    assert_eq!(
        run(&mut ed, "tally"),
        "1 0",
        "the other pane's move is not delivered"
    );
    // A bad filter is refused when subscribing.
    h.load(
        &mut ed,
        "q",
        r#"local ed = ...
        local ok, e = pcall(ed.on, ed, "selection", { colour = "red" }, function() end)
        ed:command("err", "", function(ed) ed:notify(tostring(ok) .. " " .. tostring(e):match("unknown filter key [%w\"]+") ) end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "err"), "false unknown filter key \"colour\"");
}

// ---- Task 2 ----

#[test]
fn a_plugin_buffer_with_local_keys() {
    let (mut ed, main) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("make", "", function(ed)
            local b = ed:buffer{ name = "t", text = "a\nb\n", read_only = true }
            ed:bind_local(b, "normal", { F9 = "move-line-down" })
            B = b
        end)
        ed:command("global", "", function(ed) ed:notify("global") end)
        ed:bind("normal", { F9 = "global" })
        ed:command("refill", "", function(ed) ed:set_text(B, "x\ny\nz\n") end)
        ed:command("same", "", function(ed)
            ed:notify(tostring(ed:buffer_of(ed:focus()) == B))
        end)"#,
    )
    .unwrap();
    ed.run_named("make", &Context::default());
    assert_eq!(h.take_error(), None);
    let doc = ed
        .documents()
        .find(|(_, d)| d.name() == Some("t"))
        .map(|(id, _)| id)
        .expect("the scratch buffer");
    let v = ed.open_view(doc).unwrap();
    press(&mut ed, "F9");
    assert_eq!(ed.cursor_position(v), Some(2), "moved a line down");
    assert_eq!(run(&mut ed, "same"), "true");
    ed.run_named("refill", &Context::default());
    assert_eq!(ed.document(doc).unwrap().text().to_string(), "x\ny\nz\n");
    ed.set_focus(main).unwrap();
    press(&mut ed, "F9");
    assert_eq!(ed.message(), "global");
    h.unload(&mut ed, "p").unwrap();
    assert!(ed.document(doc).is_none(), "its buffer went with it");
}

// ---- Task 3 ----

#[test]
fn a_plugin_opens_a_float_panel_and_closes_it() {
    let (mut ed, main) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("show", "", function(ed)
            local a = ed:buffer{ name = "a", text = "left\n" }
            local b = ed:buffer{ name = "b", text = "right\n" }
            P = ed:panel{ title = "X", collapse_below = 0,
                panes = { { buffer = a, width = "40%" }, { buffer = b, primary = true } },
                focus = 2 }
            ed:panel_set(P, { header = "~/a" })
            ed:notify(tostring(ed:focus() == ed:panel_pane(P, 2)))
        end)
        ed:command("shut", "", function(ed) ed:panel_close(P) end)
        ed:command("bad", "", function(ed)
            local ok, e = pcall(ed.panel, ed, { kind = "nope", panes = {} })
            ed:notify(tostring(e):match("kind \"nope\"") or "?")
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "show"), "true");
    assert_eq!(h.take_error(), None);
    let shown = ed.panels().next().expect("a panel");
    assert_eq!((shown.title, shown.header), ("X", "~/a"));
    assert_eq!(shown.panes.len(), 2);
    ed.run_named("shut", &Context::default());
    assert_eq!(ed.panels().count(), 0);
    assert_eq!(ed.focus(), Some(main));
    assert_eq!(run(&mut ed, "bad"), "kind \"nope\"");
}

#[test]
fn a_panel_with_too_many_panes_is_refused_before_it_is_read() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("many", "", function(ed)
            local b = ed:buffer{ name = "b" }
            local panes = {}
            for i = 1, 17 do panes[i] = { buffer = b } end
            local ok, e = pcall(ed.panel, ed, { panes = panes })
            ed:notify(tostring(e):match("at most 16 panes") or tostring(e))
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "many"), "at most 16 panes");
    assert_eq!(ed.panels().count(), 0);
}

// ---- Task 4 ----

fn files(list: &[(&str, &str)]) -> PackageFiles {
    list.iter()
        .map(|&(k, v)| (k.to_owned(), v.to_owned()))
        .collect()
}

#[test]
fn require_loads_a_module_once_and_stays_inside() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let pkg = files(&[
        (
            "init.luau",
            r#"local ed = ...
            local a = require("./a")
            local b = require("a")
            local c = require("./lib/c")
            ed:command("same", "", function(ed)
                ed:notify(tostring(rawequal(a, b)) .. " " .. a.n .. " " .. c.name)
            end)
            ed:command("out", "", function(ed)
                local m = {}
                for _, name in ipairs({ "../x", "/etc/x", "lib/../a", "" }) do
                    local ok, e = pcall(require, name)
                    m[#m + 1] = tostring(e):match("is outside the plugin") and "out" or tostring(e)
                end
                local ok, e = pcall(require, "./missing")
                m[#m + 1] = tostring(e):match("no module") and "missing" or tostring(e)
                ed:notify(table.concat(m, " "))
            end)"#,
        ),
        ("a.luau", "LOADS = (LOADS or 0) + 1; return { n = LOADS }"),
        ("lib/c.luau", "return { name = 'c' }"),
    ]);
    h.load_package(&mut ed, "pkg", &pkg, PackageSource::Bundled)
        .unwrap();
    assert_eq!(run(&mut ed, "same"), "true 1 c");
    assert_eq!(run(&mut ed, "out"), "out out out out missing");
    // Its grants' source is the bundled one.
    let owner = h.owner("pkg").unwrap();
    ed.set_bundled_defaults("pkg", vec![flash_core::Capability::Save]);
    assert!(ed.plugin_grants(owner).default);
    // Unloading frees what the modules held.
    h.unload(&mut ed, "pkg").unwrap();
    assert!(h.names().next().is_none());
}

#[test]
fn a_plain_plugin_has_no_require() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("r", "", function(ed) ed:notify(tostring(require)) end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "r"), "nil");
}

#[test]
fn a_package_without_init_is_refused() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let e = h
        .load_package(
            &mut ed,
            "pkg",
            &files(&[("a.luau", "return 1")]),
            PackageSource::Bundled,
        )
        .unwrap_err();
    assert!(e.to_string().contains("init.luau"), "{e}");
}
