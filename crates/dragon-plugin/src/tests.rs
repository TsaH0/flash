//! The VM and its boundary, on a real `Editor` (Stage 12b T5).

use std::time::{Duration, Instant};

use dragon_core::{Context, Editor, Text, ViewId};

use super::*;

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn host() -> Host {
    Host::new(Limits::default()).unwrap()
}

fn run(ed: &mut Editor, name: &str) {
    ed.run_named(name, &Context::default());
}

#[test]
fn a_script_command_runs_and_edits_through_a_proposal() {
    let (mut ed, v) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "shout",
        r#"
            local ed = ...
            ed:command("shout", "", function(ed, arg)
                local v = ed:focus()
                ed:propose(v, ed:revision(v), { 0, 0, arg or "!" })
            end)
            ed:command("late", "", function(ed)
                local v = ed:focus()
                local rev = ed:revision(v)
                ed:propose(v, rev, { 0, 0, "x" })
                local ok, why = ed:propose(v, rev, { 0, 0, "y" })
                error(why)
            end)
            "#,
    )
    .unwrap();
    let owner = h.owner("shout").unwrap();
    let cmd = ed.commands().id("shout").unwrap();
    assert_eq!(ed.commands().info(cmd).unwrap().owner, owner);
    ed.run_named(
        "shout",
        &Context {
            arg: Some("hi"),
            ..Context::default()
        },
    );
    assert_eq!(text(&ed, v), "hiabc");
    assert_eq!(h.take_error(), None);
    ed.undo(v).unwrap();
    assert_eq!(text(&ed, v), "abc", "one undo step");
    run(&mut ed, "late");
    assert_eq!(text(&ed, v), "xabc", "the stale proposal changed nothing");
    match h.take_error() {
        Some(PluginError::Runtime(why)) => assert!(why.contains("stale"), "{why}"),
        other => panic!("{other:?}"),
    }
    assert!(ed.message().contains("stale"), "{}", ed.message());
}

#[test]
fn script_commands_nest_through_run_up_to_64() {
    let (mut ed, v) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "loop",
        r#"
        local ed = ...
        ed:command("a", "", function(ed) ed:run("b") end)
        ed:command("b", "", function(ed) ed:run("a") end)
        ed:command("edit", "", function(ed)
            local v = ed:focus()
            ed:propose(v, ed:revision(v), { 0, 0, "ok" })
        end)
        "#,
    )
    .unwrap();
    run(&mut ed, "a");
    assert_eq!(
        h.take_error(),
        Some(PluginError::Runtime("command nesting over 64".into()))
    );
    run(&mut ed, "edit");
    assert_eq!(text(&ed, v), "okabc", "the editor is usable");
    assert_eq!(h.take_error(), None);
}

#[test]
fn an_inner_script_cannot_use_the_outer_handle() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "nest",
        r#"
        local ed = ...
        local outer
        ed:command("outer", "", function(ed) outer = ed; ed:run("inner") end)
        ed:command("inner", "", function(ed)
            local ok, e = pcall(function() return outer:focus() end)
            assert(not ok)
            error(tostring(e))
        end)
        "#,
    )
    .unwrap();
    run(&mut ed, "outer");
    match h.take_error() {
        Some(PluginError::Runtime(e)) => assert!(e.contains("borrow"), "{e}"),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_handle_kept_past_its_call_is_dead() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "keep",
        r#"
        local loaded = ...
        local kept
        loaded:command("keep", "", function(ed) kept = ed end)
        loaded:command("use", "", function(ed)
            local ok, e = pcall(function() return kept:focus() end)
            local ok2, e2 = pcall(function() return loaded:focus() end)
            assert(not ok and not ok2)
            error(tostring(e) .. " / " .. tostring(e2))
        end)
        "#,
    )
    .unwrap();
    run(&mut ed, "keep");
    run(&mut ed, "use");
    match h.take_error() {
        Some(PluginError::Runtime(e)) => {
            assert_eq!(e.matches("destructed").count(), 2, "{e}");
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_runaway_command_is_interrupted_at_its_budget() {
    let (mut ed, v) = editor("abc");
    let budget = Duration::from_millis(20);
    let mut h = Host::new(Limits {
        command_budget: budget,
        ..Limits::default()
    })
    .unwrap();
    h.load(
        &mut ed,
        "spin",
        r#"
        local ed = ...
        ed:command("spin", "", function() while true do end end)
        ed:command("poll", "", function(ed)
            while true do ed:revision(ed:focus()) end
        end)
        "#,
    )
    .unwrap();
    let before = ed.view_document(v).unwrap().1.revision();
    for name in ["spin", "poll"] {
        let start = Instant::now();
        run(&mut ed, name);
        let took = start.elapsed();
        assert_eq!(h.take_error(), Some(PluginError::Interrupted), "{name}");
        assert!(took >= budget, "{name}: {took:?}");
        assert!(
            took < budget + Duration::from_millis(10),
            "{name}: {took:?}"
        );
        assert_eq!(text(&ed, v), "abc");
        assert_eq!(ed.view_document(v).unwrap().1.revision(), before);
    }
}

#[test]
fn the_memory_limit_refuses_and_keeps_the_editor() {
    let (mut ed, v) = editor("abc");
    let mut h = Host::new(Limits {
        command_budget: Duration::from_secs(10),
        ..Limits::default()
    })
    .unwrap();
    h.load(
        &mut ed,
        "hog",
        r#"
        local ed = ...
        ed:command("hog", "", function(ed)
            local v = ed:focus()
            ed:propose(v, ed:revision(v), { 0, 0, "kept" })
            local t = {}
            for i = 1, 100000000 do t[i] = string.rep("x", 64) .. i end
        end)
        ed:command("after", "", function(ed)
            local v = ed:focus()
            ed:propose(v, ed:revision(v), { 0, 0, "+" })
        end)
        "#,
    )
    .unwrap();
    run(&mut ed, "hog");
    assert_eq!(h.take_error(), Some(PluginError::Memory));
    assert_eq!(text(&ed, v), "keptabc", "the earlier proposal stays, whole");
    h.collect();
    run(&mut ed, "after");
    assert_eq!(h.take_error(), None);
    assert_eq!(text(&ed, v), "+keptabc");
}

const RELOADED: &str = r#"
    local ed = ...
    local v = ed:focus()
    ed:command("one", "", function() end)
    ed:command("two", "", function() end)
    ed:on("selection", function() end)
    ed:state(v, "k", { 1, 2, 3 })
"#;

#[test]
fn unload_removes_everything_and_frees_the_vm_memory() {
    let (mut ed, v) = editor("abc");
    let mut h = host();
    let baseline = ed.registry_slots();
    h.load(&mut ed, "p", RELOADED).unwrap();
    let owner = h.owner("p").unwrap();
    assert!(ed.view_state(v, owner, "k").is_some());
    h.unload(&mut ed, "p");
    assert!(ed.view_state(v, owner, "k").is_none());
    assert_eq!(ed.commands().id("one"), None);
    h.collect();
    let after_one = h.used_memory();
    let one_load = ed.registry_slots();
    for _ in 0..100 {
        h.load(&mut ed, "p", RELOADED).unwrap();
        h.unload(&mut ed, "p");
    }
    h.collect();
    assert_eq!(
        ed.registry_slots(),
        one_load,
        "slots reused, from {baseline:?}"
    );
    let grown = h.used_memory().abs_diff(after_one);
    assert!(grown <= 64 * 1024, "VM memory moved {grown} bytes");
    assert_eq!(h.owner("p"), None, "an unloaded plugin is gone");
}

#[test]
fn a_plugin_unloading_itself_from_its_command_is_safe() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "bye",
        r#"
            local ed = ...
            ed:command("bye", "", function(ed)
                ed:unload()
                local ok = pcall(function() ed:command("again", "", function() end) end)
                ed:notify(ok and "registered" or "refused")
            end)
            "#,
    )
    .unwrap();
    run(&mut ed, "bye");
    assert_eq!(ed.message(), "refused");
    assert_eq!(ed.commands().id("bye"), None);
    assert_eq!(ed.commands().id("again"), None);
    h.unload(&mut ed, "bye");
    assert_eq!(h.owner("bye"), None);
}

#[test]
fn the_sandbox_has_no_io() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "probe",
        r#"
        local ed = ...
        local seen = {
            type(io), type(os), type(require), type(loadstring), type(load),
            type(dofile), type(print), type(math.random), type(math.randomseed),
            type(debug), type(getfenv), type(setfenv),
        }
        x_leaked = 1
        local frozen = not pcall(function() string.rep = nil end)
        ed:notify(table.concat(seen, ",") .. (frozen and " frozen" or " writable"))
        "#,
    )
    .unwrap();
    assert_eq!(
        ed.message(),
        "nil,nil,nil,nil,nil,nil,nil,nil,nil,nil,nil,nil frozen"
    );
    h.load(&mut ed, "other", "local ed = ... ed:notify(type(x_leaked))")
        .unwrap();
    assert_eq!(ed.message(), "nil", "plugins do not share globals");
}

#[test]
fn a_load_error_is_reported_and_registers_nothing() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    assert!(matches!(
        h.load(&mut ed, "bad", "local x = "),
        Err(PluginError::Load(_))
    ));
    assert!(matches!(
        h.load(
            &mut ed,
            "half",
            "local ed = ... ed:command('half', '', function() end) error('boom')"
        ),
        Err(PluginError::Runtime(e)) if e.contains("boom")
    ));
    assert_eq!(ed.commands().id("half"), None, "a failed load is undone");
}

#[test]
fn an_entry_reports_only_what_it_changed() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "fx",
        r#"
        local ed = ...
        ed:command("idle", "", function(ed) ed:revision(ed:focus()) end)
        ed:command("edit", "", function(ed)
            local v = ed:focus()
            ed:propose(v, ed:revision(v), { 0, 0, "x" })
        end)
        ed:command("move", "", function(ed) ed:set_ranges(ed:focus(), { 2, 2 }) end)
        ed:mode("pending")
        ed:command("pend", "", function(ed) ed:set_mode(ed:focus(), "pending") end)
        local said = 0
        ed:command("say", "", function(ed) said = said + 1; ed:notify("hello " .. said) end)
        ed:command("nested", "", function(ed) ed:run("say") end)
        "#,
    )
    .unwrap();
    let fx = ed.run_named("idle", &Context::default());
    assert!(!fx.text && !fx.selection && !fx.scroll, "{fx:?}");
    let fx = ed.run_named("edit", &Context::default());
    assert!(fx.text && fx.scroll, "{fx:?}");
    let fx = ed.run_named("move", &Context::default());
    assert!(fx.selection && !fx.text, "{fx:?}");
    let fx = ed.run_named("pend", &Context::default());
    assert!(fx.mode, "a mode change is drawn: {fx:?}");
    for name in ["say", "nested"] {
        let fx = ed.run_named(name, &Context::default());
        assert!(fx.message, "{name}: a message is drawn: {fx:?}");
    }
}

#[test]
fn move_graphemes_steps_whole_clusters() {
    // "a", a thumbs-up with a skin tone (8 bytes, one cluster), "b".
    let (mut ed, _) = editor("a\u{1F44D}\u{1F3FD}b");
    let mut h = host();
    h.load(
        &mut ed,
        "g",
        r#"
            local ed = ...
            ed:command("g", "", function(ed)
                local v = ed:focus()
                ed:notify(table.concat({
                    ed:move_graphemes(v, 9, -1),
                    ed:move_graphemes(v, 1, 1),
                    ed:move_graphemes(v, 10, -2),
                    ed:move_graphemes(v, 0, -1),
                    ed:move_graphemes(v, 10, 5),
                }, ","))
            end)
        "#,
    )
    .unwrap();
    run(&mut ed, "g");
    assert_eq!(ed.message(), "1,9,1,0,10");
}
