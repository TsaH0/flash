//! Stage 13a: the plugin platform (`docs/superpowers/plans/2026-11-29-stage-13a-plugin-core-and-explorer.md`).

use std::path::Path;
use std::time::{Duration, Instant};

use flash_core::{
    Context, Editor, Event, PluginOp, Range, Selection, Text, ViewId, parse_sequence,
};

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

// ---- Task 5 ----

const FRAME: Duration = Duration::from_millis(2);

#[test]
fn a_task_waits_for_input_and_resumes_with_a_live_handle() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("ask", "", function(ed)
            ed:task(function(ed)
                SAVED = ed
                local s = ed:input{ prompt = "name: " }
                ed:notify("got " .. tostring(s))
            end)
        end)
        ed:command("stale", "", function(ed)
            local ok, e = pcall(function() SAVED:notify("x") end)
            ed:notify(tostring(e):match("task handle used outside its task") or tostring(e))
        end)
        ed:command("outside", "", function(ed)
            local ok, e = pcall(ed.input, ed, { prompt = "x" })
            ed:notify(tostring(e):match("only in a task") or tostring(e))
        end)"#,
    )
    .unwrap();
    run(&mut ed, "ask");
    assert!(ed.prompt().is_none(), "it starts at the next resume");
    assert!(h.has_ready());
    h.resume_due(&mut ed, FRAME);
    assert_eq!(ed.prompt().unwrap().label(), "name: ");
    press(&mut ed, "x y ret");
    h.resume_due(&mut ed, FRAME);
    assert_eq!(ed.message(), "got xy");
    assert_eq!(h.take_error(), None);
    assert_eq!(run(&mut ed, "stale"), "task handle used outside its task");
    assert_eq!(run(&mut ed, "outside"), "only in a task");
    assert_eq!(h.live_tasks(h.owner("p").unwrap()), 0, "it finished");
}

#[test]
fn confirm_answers_true_or_false() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("ask", "", function(ed)
            ed:task(function(ed) ed:notify(tostring(ed:confirm("Trash a?"))) end)
        end)"#,
    )
    .unwrap();
    for (keys, said) in [("y", "true"), ("n", "false"), ("esc", "false")] {
        run(&mut ed, "ask");
        h.resume_due(&mut ed, FRAME);
        assert!(ed.prompt().unwrap().label().starts_with("Trash a?"));
        press(&mut ed, keys);
        h.resume_due(&mut ed, FRAME);
        assert_eq!(ed.message(), said, "{keys}");
    }
}

/// Iterations of `for i = 1, n do end` that take about a millisecond.
fn per_ms(h: &mut Host, ed: &mut Editor) -> f64 {
    h.load(
        ed,
        "calibrate",
        r#"local ed = ...
        ed:command("spin", "", function(ed, arg) local n = tonumber(arg) for i = 1, n do end end)"#,
    )
    .unwrap();
    let n = 2_000_000;
    let t = Instant::now();
    ed.run_named(
        "spin",
        &Context {
            arg: Some(&n.to_string()),
            ..Context::default()
        },
    );
    n as f64 / (t.elapsed().as_secs_f64() * 1000.0)
}

#[test]
fn resumes_in_one_frame_stop_at_the_budget() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let half_ms = (per_ms(&mut h, &mut ed) / 2.0) as u64;
    h.load(
        &mut ed,
        "p",
        &format!(
            r#"local ed = ...
            DONE = 0
            ed:command("go", "", function(ed)
                for t = 1, 10 do
                    ed:task(function(ed)
                        ed:input{{ prompt = "x" }}
                        for i = 1, {half_ms} do end
                        DONE = DONE + 1
                    end)
                end
            end)
            ed:command("done", "", function(ed) ed:notify(tostring(DONE)) end)"#
        ),
    )
    .unwrap();
    run(&mut ed, "go");
    // All ten start and ask: the first gets the prompt, the other nine
    // are answered at once (a prompt is open).
    h.resume_due(&mut ed, Duration::from_secs(10));
    h.resume_due(&mut ed, FRAME);
    let first: usize = run(&mut ed, "done").parse().unwrap();
    assert!((1..=5).contains(&first), "resumed {first} in one frame");
    h.resume_due(&mut ed, Duration::from_secs(10));
    assert_eq!(run(&mut ed, "done"), "9", "the rest in the next frame");
    press(&mut ed, "ret");
    h.resume_due(&mut ed, FRAME);
    assert_eq!(run(&mut ed, "done"), "10");
}

#[test]
fn reload_drops_a_waiting_task() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let source = r#"local ed = ...
        ed:command("ask", "", function(ed)
            ed:task(function(ed)
                local s = ed:input{ prompt = "name: " }
                ed:notify("resumed " .. tostring(s))
            end)
        end)"#;
    h.load(&mut ed, "p", source).unwrap();
    let old = h.owner("p").unwrap();
    run(&mut ed, "ask");
    h.resume_due(&mut ed, FRAME);
    assert!(ed.prompt().is_some());
    h.reload(&mut ed, "p", source).unwrap();
    let new = h.owner("p").unwrap();
    assert!(ed.prompt().is_none(), "its prompt closed with it");
    ed.notify("");
    press(&mut ed, "ret");
    h.resume_due(&mut ed, FRAME);
    assert_eq!(ed.message(), "", "nothing resumed");
    assert_eq!((h.live_tasks(old), h.live_tasks(new)), (0, 0));
    assert!(!h.has_ready());
}

#[test]
fn caps_on_tasks_and_requests() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("many", "", function(ed)
            for i = 1, 64 do ed:task(function(ed) ed:input{ prompt = "x" } end) end
            local ok, e = pcall(ed.task, ed, function() end)
            ed:notify(tostring(e):match("at most 64 tasks") or tostring(e))
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "many"), "at most 64 tasks");
    // 64 tasks ask; the 33rd outstanding request is refused (its task
    // fails), the rest wait.
    h.resume_due(&mut ed, Duration::from_secs(10));
    let e = h.take_error().expect("a refusal");
    assert!(e.to_string().contains("at most 32 requests"), "{e}");
}

#[test]
fn a_bare_yield_ends_the_task_with_a_reason() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("go", "", function(ed) ed:task(function(ed) coroutine.yield() end) end)"#,
    )
    .unwrap();
    run(&mut ed, "go");
    h.resume_due(&mut ed, FRAME);
    let e = h.take_error().unwrap();
    assert!(e.to_string().contains("coroutine.yield"), "{e}");
    assert_eq!(h.live_tasks(h.owner("p").unwrap()), 0);
}

#[test]
fn timers_run_their_functions_and_cancel() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        N = 0
        ed:command("go", "", function(ed)
            ed:after(10, function(ed) ed:notify("after") end)
            T = ed:every(5, function(ed) N = N + 1 end)
        end)
        ed:command("stop", "", function(ed) T:cancel() end)
        ed:command("n", "", function(ed) ed:notify(tostring(N)) end)"#,
    )
    .unwrap();
    run(&mut ed, "go");
    let at = |ms: u64| flash_core::Timestamp::from_nanos(ms * 1_000_000);
    ed.tick_at(at(5));
    h.resume_due(&mut ed, FRAME);
    ed.tick_at(at(10));
    h.resume_due(&mut ed, FRAME);
    assert_eq!(ed.message(), "after");
    assert_eq!(run(&mut ed, "n"), "2");
    run(&mut ed, "stop");
    h.resume_due(&mut ed, FRAME);
    ed.tick_at(at(100));
    h.resume_due(&mut ed, FRAME);
    assert_eq!(run(&mut ed, "n"), "2", "cancelled");
    assert_eq!(ed.deadline(), None, "and gone from the editor");
}

#[test]
fn new_event_kinds_reach_hooks() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        SEEN = {}
        ed:on("buffer, save, focus, resize", function(ed, events)
            for _, e in ipairs(events) do
                SEEN[#SEEN + 1] = e.kind .. (e.width and (":" .. e.width) or "")
                    .. (e.buffer and ":b" or "")
            end
        end)
        ed:command("seen", "", function(ed) ed:notify(table.concat(SEEN, " ")) end)"#,
    )
    .unwrap();
    let doc = ed.open(Text::from("x"), None);
    ed.close_document(doc).unwrap();
    ed.handle(&Event::Focus { gained: false });
    ed.handle(&Event::Focus { gained: true });
    ed.handle(&Event::Resize {
        width: 70,
        height: 20,
    });
    assert_eq!(
        run(&mut ed, "seen"),
        "buffer-opened:b buffer-closed:b focus-lost focus-gained resize:70"
    );
}

// ---- Task 6 ----

/// Answers every plugin file request at once from `answer` (a fake file
/// worker).
fn answer_io(
    h: &mut Host,
    ed: &mut Editor,
    answer: impl Fn(&flash_core::PluginIoOp) -> flash_core::IoAnswer,
) -> usize {
    let mut n = 0;
    for r in ed.take_requests() {
        if let flash_core::Request::PluginIo { by, ticket, op } = r {
            h.deliver(by, ticket, answer(&op));
            n += 1;
        }
    }
    n
}

#[test]
fn fs_calls_yield_and_need_a_task() {
    use flash_core::fsjob::{Entry, EntryKind, FsOpKind, FsResult};
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("outside", "", function(ed)
            local ok, e = pcall(ed.fs_list, ed, "/")
            ed:notify(tostring(e):match("only in a task") or tostring(e))
        end)
        ed:command("ls", "", function(ed)
            ed:task(function(ed)
                local entries, truncated = ed:fs_list("/d", { hidden = true })
                local e = entries[1]
                local text, why = ed:fs_read("/d/bin")
                local ok, err = ed:fs_trash("/d/x")
                ed:notify(e.name .. " " .. e.kind .. " " .. e.path .. " " .. tostring(truncated)
                    .. " " .. tostring(text) .. " " .. why .. " " .. tostring(ok) .. " " .. err)
            end)
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "outside"), "only in a task");
    run(&mut ed, "ls");
    let entry = Entry {
        name: "a\u{fffd}".into(),
        raw: b"a\xff".to_vec(),
        path: b"/d/a\xff".to_vec(),
        kind: EntryKind::File,
        size: 1,
        mtime: 0,
        link_target: None,
    };
    let answer = |op: &flash_core::PluginIoOp| match op {
        flash_core::PluginIoOp::Fs(FsOpKind::List { dir, hidden: true })
            if dir == Path::new("/d") =>
        {
            flash_core::IoAnswer::Fs(FsResult::Entries {
                entries: vec![entry.clone()],
                truncated: false,
            })
        }
        flash_core::PluginIoOp::Fs(FsOpKind::Read { .. }) => {
            flash_core::IoAnswer::Fs(FsResult::Binary)
        }
        flash_core::PluginIoOp::Fs(FsOpKind::Trash(_)) => {
            flash_core::IoAnswer::Fs(FsResult::Err("refused".into()))
        }
        other => panic!("{other:?}"),
    };
    for _ in 0..4 {
        h.resume_due(&mut ed, FRAME);
        answer_io(&mut h, &mut ed, answer);
    }
    assert_eq!(
        ed.message(),
        "a\u{fffd} file \u{0}raw:2f642f61ff false nil binary nil refused"
    );
}

#[test]
fn a_task_awaits_a_core_service_answer_as_it_does_a_file_call() {
    use flash_core::fsjob::{FsOpKind, FsResult};
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("outside", "", function(ed)
            local r = ed:service("core.fs").read(ed, "/d/a")
            ed:notify(type(r) .. " " .. type(r.ticket))
        end)
        ed:command("read", "", function(ed)
            ed:task(function(ed)
                local fs = ed:service("core.fs")
                local text = fs.read(ed, "/d/a")
                local missing, why = fs.read(ed, "/d/b")
                local out = ed:service("core.proc").run(ed, { "true" })
                ed:notify(type(text) .. " " .. text .. " " .. tostring(missing) .. " " .. why
                    .. " " .. type(out))
            end)
        end)"#,
    )
    .unwrap();
    // `core.proc` runs only what the caller may run.
    ed.set_plugin_source(h.owner("p").unwrap(), "/cfg/p.luau");
    ed.load_config(
        "test",
        Some("[plugins.p]\npath = \"/cfg/p.luau\"\nallow = [\"run:true\"]\n"),
    );
    // Outside a task, the ticket (as before).
    assert_eq!(run(&mut ed, "outside"), "table number");
    drop(ed.take_requests());
    run(&mut ed, "read");
    let answer = |op: &flash_core::PluginIoOp| match op {
        flash_core::PluginIoOp::Fs(FsOpKind::Read { path, .. }) if path == Path::new("/d/a") => {
            flash_core::IoAnswer::Fs(FsResult::Text("contents".into()))
        }
        flash_core::PluginIoOp::Fs(FsOpKind::Read { .. }) => {
            flash_core::IoAnswer::Fs(FsResult::Err("not found".into()))
        }
        flash_core::PluginIoOp::Run(job) if job.cmd == ["true"] => {
            flash_core::IoAnswer::Run(Ok(flash_core::procjob::RunOutput {
                code: Some(0),
                signal: None,
                stdout: String::new(),
                stderr: String::new(),
                timed_out: false,
                truncated: false,
                ms: 1,
            }))
        }
        other => panic!("{other:?}"),
    };
    let mut asked = 0;
    for _ in 0..4 {
        h.resume_due(&mut ed, FRAME);
        asked += answer_io(&mut h, &mut ed, answer);
    }
    assert_eq!(asked, 3, "one request a call");
    assert_eq!(ed.message(), "string contents nil not found table");
}

#[test]
fn an_exact_path_goes_back_exactly() {
    use flash_core::fsjob::FsOpKind;
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("t", "", function(ed)
            ed:task(function(ed) ed:fs_trash("\0raw:2f642f61ff") end)
        end)"#,
    )
    .unwrap();
    run(&mut ed, "t");
    h.resume_due(&mut ed, FRAME);
    let ops: Vec<_> = ed
        .take_requests()
        .into_iter()
        .filter_map(|r| match r {
            flash_core::Request::PluginIo {
                op: flash_core::PluginIoOp::Fs(FsOpKind::Trash(p)),
                ..
            } => Some(p),
            _ => None,
        })
        .collect();
    use std::os::unix::ffi::OsStrExt;
    assert_eq!(ops.len(), 1);
    assert_eq!(ops[0].as_os_str().as_bytes(), b"/d/a\xff");
}

#[test]
fn path_helpers() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.set_places(
        Path::new("/home/u"),
        Path::new("/work"),
        Path::new("/home/u/.local/share"),
    );
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("t", "", function(ed)
            local r = {
                path.join("/a", "b", "c.rs"),
                path.parent("/a/b"),
                path.parent("/"),
                path.name("/a/b.rs"),
                path.ext("/a/b.rs"),
                tostring(path.ext("/a/b")),
                path.home(),
                path.start(),
                path.name("\0raw:2f61ff"),
            }
            ed:notify(table.concat(r, "|"))
        end)"#,
    )
    .unwrap();
    assert_eq!(
        run(&mut ed, "t"),
        "/a/b/c.rs|/a|/|b.rs|rs|nil|/home/u|/work|\u{0}raw:61ff"
    );
}

// ---- Task 7 ----

#[test]
fn plugins_lists_cost_grants_and_the_heap() {
    let (mut ed, _) = editor("abc");
    ed.set_bundled_defaults(
        "explorer",
        vec![flash_core::Capability::from_name("fs.read:~").unwrap()],
    );
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("boom", "", function(ed) error("bad") end)
        ed:command("list", "", function(ed)
            local out = {}
            for _, p in ipairs(ed:plugins()) do
                local g = p.grants[1]
                out[#out + 1] = p.name .. ":" .. p.state .. ":" .. tostring(p.entries > 0)
                    .. ":" .. (g and (g.scope .. (g.default and "*" or "")) or "-")
                    .. ":" .. tostring(p.error)
            end
            ed:notify(table.concat(out, " ") .. " " .. tostring(ed:vm_heap() > 0))
        end)"#,
    )
    .unwrap();
    run(&mut ed, "boom");
    let said = run(&mut ed, "list");
    assert!(said.starts_with("p:loaded:true:-:"), "{said}");
    assert!(said.contains("bad"), "the last error: {said}");
    assert!(
        said.contains("explorer:lazy:false:fs.read:~*:nil"),
        "{said}"
    );
    assert!(said.ends_with(" true"), "{said}");
}

#[test]
fn the_plugins_grant_lets_a_plugin_reload_another() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(&mut ed, "q", "local ed = ...").unwrap();
    h.load(&mut ed, "p", "local ed = ...").unwrap();
    let p = h.owner("p").unwrap();
    let refused = h.serve(&mut ed, p, PluginOp::Unload { name: "q".into() }, &|_| {
        Err(std::io::Error::other("no files"))
    });
    let _ = refused;
    assert_eq!(ed.message(), "plugin p may not unload plugins");
    assert!(h.owner("q").is_some());
}

// ---- Stage 13b T2: json and hash ----

#[test]
fn json_round_trips_and_refuses_what_has_no_json() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("t", "", function(ed)
            local r = {}
            r[#r + 1] = json.encode({ 1, "two", true, json.null, { a = 1.5 } })
            r[#r + 1] = json.encode({ b = { 3 }, a = "é\n" })
            r[#r + 1] = json.encode({})
            -- A border of 3 with a hole and a named key is no array.
            local holed = { 1, 2, 3, x = 4 }
            holed[2] = nil
            local ok, holed_json = pcall(json.encode, holed)
            r[#r + 1] = ok and holed_json or "refused"
            local v = json.decode('{"x":[1,2,{"y":null}],"s":"\\u00e9"}')
            r[#r + 1] = tostring(#v.x) .. ":" .. tostring(v.x[3].y == json.null) .. ":" .. v.s
            local cyc = {}
            cyc.self = cyc
            for _, bad in ipairs({ cyc, { [true] = 1 }, { f = function() end }, 0 / 0 }) do
                local ok, e = pcall(json.encode, bad)
                r[#r + 1] = ok and "encoded?!" or "refused"
            end
            local ok = pcall(json.decode, "{")
            r[#r + 1] = ok and "decoded?!" or "refused"
            r[#r + 1] = hash.sha256("abc")
            ed:notify(table.concat(r, " | "))
        end)"#,
    )
    .unwrap();
    assert_eq!(
        run(&mut ed, "t"),
        "[1,\"two\",true,null,{\"a\":1.5}] | {\"a\":\"é\\n\",\"b\":[3]} | [] | refused | 3:true:é | refused | refused | refused | refused | refused | ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
}

/// Deep nesting in decoded text is refused, not followed down the stack:
/// a plugin decodes what a server sent (review of the performance patch,
/// which moved decoding to sonic-rs).
#[test]
fn json_decode_refuses_deep_nesting() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("t", "", function(ed)
            local r = {}
            for _, n in ipairs({ 100, 200, 100000, 1000000 }) do
                local text = string.rep("[", n) .. string.rep("]", n)
                local ok = pcall(json.decode, text)
                r[#r + 1] = ok and "decoded" or "refused"
            end
            ed:notify(table.concat(r, " "))
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "t"), "decoded refused refused refused");
}

// ---- Stage 13c-1: decorations ----

#[test]
fn decorate_adds_signs_and_text_and_unmark_removes_them() {
    let (mut ed, view) = editor("a\nb\nc\n");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("deco", "", function(ed)
            local n = ed:decorate(ed:focus(), {
                { line = 0, sign = "+", sign_scope = "ui.sign.added" },
                { line = 2, text = "hint", line_scope = "ui.line.highlight" },
            })
            local ok, e = pcall(ed.decorate, ed, ed:focus(), { { line = 0, sign = "ab" } })
            local ok2, e2 = pcall(ed.decorate, ed, ed:focus(), { { line = 99 } })
            ed:notify(n .. " " .. (tostring(e):match("one character") or tostring(e))
                .. " " .. (tostring(e2):match("no line 99") or tostring(e2)))
        end)
        ed:command("clear", "", function(ed) ed:notify(tostring(ed:unmark(ed:focus()))) end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "deco"), "2 one character no line 99");
    let doc = ed.view(view).unwrap().doc();
    assert_eq!(ed.document(doc).unwrap().markers().signs(), 1);
    assert_eq!(run(&mut ed, "clear"), "2");
    assert_eq!(ed.document(doc).unwrap().markers().signs(), 0);
}

#[test]
fn a_visible_hook_decorates_the_lines_on_screen() {
    let text: String = (0..50).map(|i| format!("{i}\n")).collect();
    let (mut ed, view) = editor(&text);
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        SEEN = ""
        ed:on("visible", function(ed, events)
            for _, e in ipairs(events) do
                SEEN = e.first .. "-" .. e.last
                ed:unmark(e.view)
                local items = {}
                for l = e.first, e.last do items[#items + 1] = { line = l, text = "v" } end
                ed:decorate(e.view, items)
            end
        end)
        ed:command("seen", "", function(ed) ed:notify(SEEN) end)"#,
    )
    .unwrap();
    ed.flush_events();
    assert_eq!(run(&mut ed, "seen"), "0-22");
    press(&mut ed, "g e");
    let seen = run(&mut ed, "seen");
    let (first, last) = seen.split_once('-').unwrap();
    let (first, last): (usize, usize) = (first.parse().unwrap(), last.parse().unwrap());
    assert!(first > 20 && last >= 49, "{seen}");
    let doc = ed.view(view).unwrap().doc();
    let markers = ed.document(doc).unwrap().markers();
    // Decorated ones only: the jump list keeps markers too.
    assert_eq!(
        markers
            .iter()
            .filter(|m| markers.decor(m.id).is_some())
            .count(),
        last - first + 1,
        "the lines shown, decorated: {seen}"
    );
}

// ---- Stage 13c-2 D3: toasts ----

#[test]
fn a_toast_shows_updates_in_place_and_refuses_bad_options() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ID = ed:toast("indexing 1/2", { ms = 500 })
            ed:toast("indexing 2/2", { id = ID, scope = "ui.sign.added" })
            local ok, e = pcall(ed.toast, ed, "x", { ms = 120000 })
            ed:notify(tostring(ok) .. " " .. tostring(e):match("toast: at most %d+ ms"))
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "go"), "false toast: at most 60000 ms");
    let shown: Vec<&str> = ed.toasts().iter().map(|t| &*t.text).collect();
    assert_eq!(shown, ["indexing 2/2"]);
    assert_eq!(ed.scope_name(ed.toasts()[0].scope), Some("ui.sign.added"));
    // Gone with its plugin.
    h.unload(&mut ed, "p");
    assert!(ed.toasts().is_empty());
}

// ---- Stage 13c-2 D4: status-line segments ----

#[test]
fn a_segment_runs_when_its_view_changes_and_an_error_is_reported() {
    let (mut ed, _) = editor("abc def");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        N = 0
        ed:segment("lines", function(ed, v)
            N = N + 1
            return ed:line_count(v) .. " lines"
        end)
        ed:segment("bad", function(ed, v) error("boom") end)
        ed:command("n", "", function(ed) ed:notify(tostring(N)) end)
        ed:command("off", "", function(ed) ed:segment("bad", nil) end)"#,
    )
    .unwrap();
    ed.flush_events();
    assert!(ed.message().contains("boom"), "{}", ed.message());
    assert_eq!(ed.segment_texts().collect::<Vec<_>>(), ["1 lines"]);
    press(&mut ed, "l l w");
    assert_eq!(run(&mut ed, "n"), "1", "cursor moves made none");
    run(&mut ed, "off");
    press(&mut ed, "i x");
    assert_eq!(run(&mut ed, "n"), "3", "the mode, then the edit");
    h.unload(&mut ed, "p");
    assert_eq!(ed.segment_texts().count(), 0);
}

// ---- Stage 13c-2 D7: services and events between plugins ----

#[test]
fn a_service_runs_as_its_provider_on_copies_and_goes_with_it() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        local count = 0
        ed:provide("counter", {
            add = function(ed, t)
                count = count + t.n
                t.n = 0
                ed:toast("from p")
                return { total = count }
            end,
        })"#,
    )
    .unwrap();
    h.load(
        &mut ed,
        "q",
        r#"local ed = ...
        ed:command("use", "", function(ed)
            local svc = ed:service("counter")
            local t = { n = 5 }
            local r = svc.add(ed, t)
            local ok, e = pcall(svc.add, ed, { n = function() end })
            local taken, why = pcall(ed.provide, ed, "counter", {})
            KEPT = svc
            ed:notify(r.total .. " " .. t.n .. " " .. tostring(ok)
                .. " " .. tostring(e):match("cannot cross") .. " " .. tostring(why):match("another plugin's"))
        end)
        ed:command("in-task", "", function(ed)
            ed:task(function(ed)
                local r = ed:service("counter").add(ed, { n = 2 })
                ed:notify("task " .. r.total)
            end)
        end)
        ed:command("use-later", "", function(ed)
            local ok, e = pcall(KEPT.add, ed, { n = 1 })
            ed:notify(tostring(ed:service("counter")) .. " " .. tostring(e):match("withdrawn"))
        end)"#,
    )
    .unwrap();
    assert_eq!(
        run(&mut ed, "use"),
        "5 5 false cannot cross another plugin's",
        "the caller's table is not the provider's"
    );
    assert_eq!(
        ed.toasts()[0].owner,
        h.owner("p").unwrap(),
        "the provider acted"
    );
    run(&mut ed, "in-task");
    h.resume_due(&mut ed, FRAME);
    assert_eq!(ed.message(), "task 7", "from a task's handle");
    h.unload(&mut ed, "p");
    assert_eq!(run(&mut ed, "use-later"), "nil withdrawn");
}

/// A service of the core's or of another runtime (ADR-019), doubling.
struct Double;

impl flash_core::service::ServiceHandler for Double {
    fn invoke(
        &self,
        _: &mut Editor,
        _: flash_core::Owner,
        _: &str,
        args: flash_core::service::ServiceValue,
    ) -> Result<flash_core::service::ServiceOutcome, flash_core::service::ServiceError> {
        use flash_core::service::{ServiceOutcome, ServiceValue};
        let n = args
            .as_list()
            .and_then(|a| a.first()?.as_int())
            .unwrap_or(0);
        Ok(ServiceOutcome::Ready(ServiceValue::Int(2 * n)))
    }
}

#[test]
fn luau_services_meet_the_editors_registry_both_ways() {
    use flash_core::service::{
        MethodSchema, ServiceDescriptor, ServiceError, ServiceOutcome, ServiceValue as V, ValueType,
    };
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:provide("greet", {
            hello = function(ed, who, n) ed:toast("from p"); return "hi " .. who, n + 1 end,
            none = function(ed) end,
            boom = function(ed) error("no") end,
        }, {2, 3})"#,
    )
    .unwrap();
    let p = h.owner("p").unwrap();
    let desc = ed.services().get("greet").unwrap();
    assert_eq!((desc.version, desc.owner), ((2, 3), p));
    // The core (or another runtime's plugin) calls it: as the provider.
    let args = V::List(vec![V::str("you"), V::Int(4)]);
    assert_eq!(
        ed.call_service("greet", 2, "hello", args),
        Ok(ServiceOutcome::Ready(V::List(vec![
            V::str("hi you"),
            V::Int(5)
        ])))
    );
    assert_eq!(ed.toasts()[0].owner, p, "the provider acted");
    assert_eq!(
        ed.call_service("greet", 2, "none", V::Null),
        Ok(ServiceOutcome::Ready(V::Null))
    );
    assert!(matches!(
        ed.call_service("greet", 2, "boom", V::Null),
        Err(ServiceError::Runtime(m)) if m.contains("no")
    ));
    assert!(matches!(
        ed.call_service("greet", 1, "none", V::Null),
        Err(ServiceError::IncompatibleVersion { .. })
    ));
    // A plugin of another runtime's service, and the core's, from Luau.
    let other = ed.new_owner("wasm:other").unwrap();
    ed.register_service(
        ServiceDescriptor {
            name: "other.math".into(),
            version: (1, 0),
            owner: other,
            methods: vec![MethodSchema::new(
                "twice",
                &[ValueType::Int],
                ValueType::Int,
            )],
        },
        std::sync::Arc::new(Double),
    )
    .unwrap();
    h.load(
        &mut ed,
        "q",
        r#"local ed = ...
        ed:command("use", "", function(ed)
            local buf = ed:service("core.buffer")
            local text = buf.text(ed, buf.focused(ed))
            local n = ed:service("other.math").twice(ed, 21)
            local ok, e = pcall(buf.text, ed, "x")
            local taken, why = pcall(ed.provide, ed, "other.math", {})
            local mine = ed:service("greet").hello(ed, "q", 1)
            ed:notify(text .. " " .. n .. " " .. tostring(e):match("invalid argument")
                .. " " .. tostring(why):match("another plugin's") .. " " .. mine)
        end)"#,
    )
    .unwrap();
    assert_eq!(
        run(&mut ed, "use"),
        "abc 42 invalid argument another plugin's hi q"
    );
    // The provider's unload withdraws it from the registry too.
    h.unload(&mut ed, "p");
    assert!(ed.services().get("greet").is_none());
    assert!(matches!(
        ed.call_service("greet", 2, "none", V::Null),
        Err(ServiceError::NotFound(_))
    ));
}

#[test]
fn a_plugin_event_reaches_hooks_on_its_name_with_copied_data() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "q",
        r#"local ed = ...
        GOT = {}
        ed:on("plugin", { name = "p:changed" }, function(ed, events)
            for _, e in ipairs(events) do
                GOT[#GOT + 1] = e.name .. " " .. e.from .. " " .. e.data.files[2]
            end
        end)
        ed:command("got", "", function(ed) ed:notify(table.concat(GOT, ",")) end)"#,
    )
    .unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:emit("changed", { files = { "a", "b" } })
            ed:emit("other", { files = { "x", "y" } })
            local ok, e = pcall(ed.emit, ed, "bad", { f = function() end })
            ed:notify(tostring(ok))
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "go"), "false");
    assert_eq!(run(&mut ed, "got"), "p:changed p b");
}

// ---- Stage 13c-3 D8: editor data ----

/// An editor on `text` as `a.rs`, attached to a pretend language server.
fn attached(text: &str) -> (Editor, flash_core::DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    ed.register_language(
        flash_core::syntax::LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    ed.load_config("test", Some("[options]\nlsp = true\n"));
    let doc = ed.open(Text::from(text), Some("a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    ed.take_requests();
    ed.lsp_attached(doc, 7);
    (ed, doc, view)
}

#[test]
fn diagnostics_read_as_they_stand_now() {
    use flash_core::lsp::{Diagnostic, Diagnostics, Severity};
    let (mut ed, doc, view) = attached("fn main() {\n    bad;\n}\n");
    let d = ed.document(doc).unwrap();
    let batch = Diagnostics {
        doc,
        session: 7,
        attachment: d.lsp_attachment().unwrap_or(0),
        revision: d.revision(),
        items: vec![Diagnostic {
            start: 16,
            end: 19,
            severity: Severity::Warning,
            message: "unused".into(),
        }],
        dropped: 0,
    };
    ed.lsp_diagnostics(batch);
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("diag", "", function(ed)
            local out = {}
            for _, d in ipairs(ed:diagnostics(ed:focus())) do
                out[#out + 1] = d.line .. ":" .. d.col .. "-" .. d.end_line .. ":" .. d.end_col
                    .. " " .. d.start .. " " .. d.severity .. " " .. d.message
            end
            ed:notify(table.concat(out, ","))
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "diag"), "1:4-1:7 16 warning unused");
    // A line typed above: it moved with its text.
    ed.set_selection(view, Selection::point(0)).unwrap();
    press(&mut ed, "i x ret esc");
    assert_eq!(run(&mut ed, "diag"), "2:4-2:7 18 warning unused");
}

#[test]
fn a_task_asks_the_language_server_for_symbols_and_its_own_request() {
    use flash_core::lsp::{Location, Reply, ReplyBody, Symbol};
    let (mut ed, doc, _) = attached("fn main() {}\n");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("ask", "", function(ed)
            ed:task(function(ed)
                local r = ed:lsp_request(ed:focus(), "custom/x", { a = 1 }, { at = 3 })
                local s = ed:symbols(ed:focus())
                local bad, why = ed:lsp_request(ed:focus(), "custom/y")
                ed:notify(r.answer .. " " .. s[1].name .. " " .. s[1].kind .. " "
                    .. s[1].start .. " " .. tostring(bad) .. " " .. why)
            end)
        end)"#,
    )
    .unwrap();
    run(&mut ed, "ask");
    let calls = |ed: &mut Editor| -> Vec<flash_core::lsp::Call> {
        ed.take_requests()
            .into_iter()
            .filter_map(|r| match r {
                flash_core::Request::LspCall(c) => Some(c),
                _ => None,
            })
            .collect()
    };
    let answer = |ed: &mut Editor, call: &flash_core::lsp::Call, body| {
        ed.lsp_reply(Reply {
            id: call.id,
            session: 7,
            doc: call.doc,
            revision: call.revision,
            body,
        });
    };
    h.resume_due(&mut ed, FRAME);
    let c = calls(&mut ed);
    assert_eq!(c.len(), 1, "{c:?}");
    assert_eq!(c[0].offset, 3);
    answer(
        &mut ed,
        &c[0],
        ReplyBody::Json(serde_json::json!({ "answer": "yes" })),
    );
    h.resume_due(&mut ed, FRAME);
    let c = calls(&mut ed);
    let revision = ed.document(doc).unwrap().revision();
    let main = Symbol {
        name: "main".into(),
        kind: 12,
        container: None,
        extent: None,
        location: Location {
            path: "a.rs".into(),
            open: Some((doc, revision, 3)),
            line: 0,
            character: 3,
            utf16: false,
            end: None,
        },
    };
    answer(&mut ed, &c[0], ReplyBody::Symbols(vec![main]));
    h.resume_due(&mut ed, FRAME);
    let c = calls(&mut ed);
    answer(&mut ed, &c[0], ReplyBody::Failed("method not found".into()));
    h.resume_due(&mut ed, FRAME);
    assert_eq!(ed.message(), "yes main function 3 nil method not found");
}

// ---- Stage 13c-3 D9: read-only marks ----

#[test]
fn a_read_only_mark_refuses_edits_inside_it() {
    let (mut ed, view) = editor("> abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("guard", "", function(ed)
            ed:notify("marked " .. ed:mark(ed:focus(), { 0, 2 }, "ui.mark", { read_only = true }))
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "guard"), "marked 1");
    let text = |ed: &Editor| ed.view_document(view).unwrap().1.text().to_string();
    ed.set_selection(view, Selection::point(1)).unwrap();
    press(&mut ed, "i x esc");
    assert_eq!(text(&ed), "> abc");
    assert!(ed.message().contains("read-only"), "{}", ed.message());
    // At its end, typing goes in.
    ed.set_selection(view, Selection::point(2)).unwrap();
    press(&mut ed, "i y esc");
    assert_eq!(text(&ed), "> yabc");
    // Deleting the prompt is refused too.
    ed.set_selection(view, Selection::single(Range::new(0, 3)))
        .unwrap();
    press(&mut ed, "d");
    assert_eq!(text(&ed), "> yabc");
}

// ---- Stage 13d-1 T4: the plugin theme layer ----

#[test]
fn theme_from_luau() {
    use flash_core::theme::{Attributes, Color};
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "t",
        r##"local ed = ...
        ed:command("set", "", function(ed)
            local n = ed:theme{
                ["ui.text"] = { fg = "#112233", bg = "black", modifiers = { "bold" } },
                ["keyword"] = "italic",
            }
            ed:notify(tostring(n))
        end)
        ed:command("bad", "", function(ed)
            local out = {}
            for _, t in { { ["ui.nope"] = "bold" }, { ["ui.text"] = { fg = "nocolor" } }, { ["ui.text"] = 3 } } do
                local ok, e = pcall(ed.theme, ed, t)
                table.insert(out, tostring(e):match("theme: [^\n]*") or tostring(e))
            end
            ed:notify(table.concat(out, ";"))
        end)
        ed:command("clear", "", function(ed) ed:notify(tostring(ed:theme(nil))) end)"##,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "set"), "2");
    let text = ed.theme().ui().text;
    assert_eq!(
        (text.fg, text.bg),
        (Color::Rgb(0x11, 0x22, 0x33), Color::Ansi(0))
    );
    assert!(text.attributes.contains(Attributes::BOLD));
    assert!(
        ed.theme()
            .get("keyword")
            .unwrap()
            .attributes
            .contains(Attributes::ITALIC)
    );
    let bad = run(&mut ed, "bad");
    assert!(
        bad.starts_with("theme: unknown ui scope \"ui.nope\";theme: ui.text: "),
        "{bad}"
    );
    assert!(
        bad.ends_with(";theme: ui.text: a style is a string or {fg?, bg?, modifiers?}"),
        "{bad}"
    );
    assert_eq!(
        ed.theme().ui().text.fg,
        Color::Rgb(0x11, 0x22, 0x33),
        "a refused call sets nothing"
    );
    assert_eq!(run(&mut ed, "clear"), "0");
    assert_ne!(ed.theme().ui().text.fg, Color::Rgb(0x11, 0x22, 0x33));
    // An unload clears it too.
    run(&mut ed, "set");
    ed.run_named(
        "plugin-unload",
        &Context {
            arg: Some("t"),
            ..Context::default()
        },
    );
    for (by, op) in ed.take_plugin_requests() {
        if let PluginOp::Unload { name } = op {
            h.unload(&mut ed, &name);
        }
        let _ = by;
    }
    assert_ne!(ed.theme().ui().text.fg, Color::Rgb(0x11, 0x22, 0x33));
}

// ---- Stage 14a: time, append, data_dir ----

#[test]
fn time_formats_and_splits_a_moment() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("t", "", function(ed)
            -- 2026-12-03 14:05:09 UTC, a Thursday.
            local t = 1796306709
            local p = time.parts(t, { utc = true })
            local ok, e = pcall(time.date, "%Y", 0 / 0)
            ed:notify(time.date("%Y-%m-%d %H:%M:%S %a", t, { utc = true }) .. " "
                .. p.wday .. " " .. p.yday .. " " .. p.offset .. " "
                .. tostring(time.now() > t - 400 * 86400) .. " " .. tostring(ok)
                .. " " .. #time.date("%Y-%m-%d"))
        end)"#,
    )
    .unwrap();
    assert_eq!(
        run(&mut ed, "t"),
        "2026-12-03 14:05:09 Thu 4 337 0 true false 10"
    );
}

#[test]
fn append_grows_a_plugins_own_buffer() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        local out = ed:buffer({ name = "out", text = "a", read_only = true })
        local notes = ed:buffer({ name = "notes", text = "x" })
        ed:command("go", "", function(ed)
            local n = ed:append(out, "bc")
            ed:append(out, "\nd")
            ed:append(notes, "y")
            local p = ed:panel({ panes = { { buffer = out }, { buffer = notes } } })
            ed:notify(n .. " " .. ed:text(ed:panel_pane(p, 1), 0, 5) .. "|"
                .. ed:text(ed:panel_pane(p, 2), 0, 2))
        end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "go"), "3 abc\nd|xy");
}

/// Stage 14: a script's hook gets only the kinds it named, though the
/// round holds others (the core hands whole batches, DECISIONS 031).
#[test]
fn a_hook_gets_only_the_kinds_it_named() {
    let (mut ed, view) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        SEEN = {}
        ed:on("document", function(ed, events)
            for _, e in ipairs(events) do SEEN[#SEEN + 1] = e.kind end
        end)
        ed:on("selection", function(ed, events) end)
        ed:command("seen", "", function(ed) ed:notify(table.concat(SEEN, ",")) end)"#,
    )
    .unwrap();
    ed.set_selection(view, Selection::point(0)).unwrap();
    press(&mut ed, "i x esc");
    assert_eq!(run(&mut ed, "seen"), "document");
}

/// Stage 14: `ed:off` removes the plugin's own hook (remove-hook).
#[test]
fn a_hook_is_removed_with_off_by_its_plugin_only() {
    let (mut ed, view) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        N = 0
        HOOK = ed:on("document", function(ed, events) N = N + 1 end)
        ed:command("off", "", function(ed) ed:notify(tostring(ed:off(HOOK)) .. tostring(ed:off(HOOK))) end)
        ed:command("n", "", function(ed) ed:notify(tostring(N)) end)
        ed:provide("leak", { hook = function(ed) return 1 end })"#,
    )
    .unwrap();
    ed.set_selection(view, Selection::point(0)).unwrap();
    press(&mut ed, "i x esc");
    assert_eq!(run(&mut ed, "n"), "1");
    assert_eq!(run(&mut ed, "off"), "truefalse");
    press(&mut ed, "i y esc");
    assert_eq!(run(&mut ed, "n"), "1", "removed");
}

#[test]
fn base64_round_trips_and_refuses_junk() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("b", "", function(ed)
            local r = {}
            for _, s in ipairs({ "", "f", "fo", "foo", "foob", "é\0x" }) do
                local e = base64.encode(s)
                r[#r + 1] = e .. "=" .. tostring(base64.decode(e) == s)
            end
            local bad, why = base64.decode("ab$c")
            r[#r + 1] = tostring(bad) .. " " .. why .. " " .. base64.decode("Zm9v\nYg==")
            ed:notify(table.concat(r, ","))
        end)"#,
    )
    .unwrap();
    assert_eq!(
        run(&mut ed, "b"),
        "=true,Zg===true,Zm8==true,Zm9v=true,Zm9vYg===true,w6kAeA===true,nil not base64 foob"
    );
}

/// Stage 14: `ed:path` is absolute for a file opened by a relative path,
/// so plugins can compare it with an agent's absolute paths.
/// A plugin that may save, saving the document at the path `ed:path`
/// gives (absolute, though it was opened relatively): its own path.
#[test]
fn a_save_at_the_documents_absolute_path_is_its_own() {
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some(std::path::PathBuf::from("/work")));
    ed.set_bundled_defaults("p", vec![flash_core::Capability::Save]);
    let doc = ed.open(Text::from("x"), Some("src/a.rs".into()));
    ed.open_view(doc).unwrap();
    let mut h = Host::new(Limits::default()).unwrap();
    let pkg = files(&[(
        "init.luau",
        r#"local ed = ...
        ed:command("s", "", function(ed) ed:run("save", ed:path(ed:focus())) end)"#,
    )]);
    h.load_package(&mut ed, "p", &pkg, PackageSource::Bundled)
        .unwrap();
    run(&mut ed, "s");
    let saves = ed
        .take_requests()
        .into_iter()
        .filter(|r| matches!(r, flash_core::Request::Save { .. }))
        .count();
    assert_eq!(saves, 1, "{}", ed.message());
}

#[test]
fn a_path_is_absolute_though_the_file_was_opened_relatively() {
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some(std::path::PathBuf::from("/work")));
    let doc = ed.open(Text::from("x"), Some("src/../src/a.rs".into()));
    ed.open_view(doc).unwrap();
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("p", "", function(ed) ed:notify(ed:path(ed:focus())) end)"#,
    )
    .unwrap();
    assert_eq!(run(&mut ed, "p"), "/work/src/../src/a.rs");
}
