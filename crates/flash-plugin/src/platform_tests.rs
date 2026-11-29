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
