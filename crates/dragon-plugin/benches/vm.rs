//! Stage 12b measurements M2–M4 and M6 (plan Task 6), and Stage 12c's
//! event tables and idle collector step (12c Task 7): the boundary's
//! costs, timed one operation at a time (criterion reports means; these
//! are p50/p99/max), against the native equivalents where there is one.
//!
//! Run: `cargo bench -p dragon-plugin --bench vm`. Output: a table, and
//! JSON lines in `$DRAGON_BENCH_JSON` if set.

use std::hint::black_box;
use std::io::Write;
use std::time::{Duration, Instant};

use dragon_core::{Context, Editor, Effects, Owner, Range, Selection, Text, Transaction, ViewId};
use dragon_plugin::{Host, Limits, PluginError};

const SAMPLES: usize = 20_000;

struct Row {
    group: &'static str,
    samples: usize,
    p50: u64,
    p99: u64,
    max: u64,
}

fn summary(group: &'static str, mut ns: Vec<u64>) -> Row {
    ns.sort_unstable();
    let pick = |p: f64| ns[((ns.len() as f64 * p) as usize).min(ns.len() - 1)];
    Row {
        group,
        samples: ns.len(),
        p50: pick(0.5),
        p99: pick(0.99),
        max: *ns.last().unwrap(),
    }
}

/// `f` timed `n` times, after a warm-up.
fn time(n: usize, mut f: impl FnMut()) -> Vec<u64> {
    for _ in 0..n / 10 {
        f();
    }
    (0..n)
        .map(|_| {
            let t = Instant::now();
            f();
            t.elapsed().as_nanos() as u64
        })
        .collect()
}

fn editor(text: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn run(ed: &mut Editor, name: &str) {
    black_box(ed.run_named(name, &Context::default()));
}

const COMMANDS: &str = r#"
local ed = ...
ed:command("noop", "", function() end)
ed:command("calls-1000", "", function(ed)
    local v = ed:focus()
    for _ = 1, 1000 do ed:revision(v) end
end)
ed:command("ranges-roundtrip", "", function(ed)
    local v = ed:focus()
    ed:set_ranges(v, ed:ranges(v))
end)
ed:command("propose-one", "", function(ed)
    local v = ed:focus()
    ed:propose(v, ed:revision(v), { 0, 1, "a" })
end)
ed:command("loop", "", function()
    local x = 0
    for i = 1, 100000 do x = x + i end
end)
ed:command("spin", "", function() while true do end end)
ed:command("poll", "", function(ed)
    local v = ed:focus()
    while true do ed:revision(v) end
end)
"#;

fn main() {
    let mut rows = Vec::new();
    let mut notes = Vec::new();

    // ---- Stage 13a-1: the interrupt on a tight loop ----
    const LOOP: &str = "local x = 0 for i = 1, 100000 do x = x + i end return x";
    let plain = mlua::Lua::new();
    let chunk = plain.load(LOOP).into_function().unwrap();
    let bare = summary(
        "tight loop, 100k steps, no interrupt (plain Luau)",
        time(200, || {
            black_box(chunk.call::<i64>(()).unwrap());
        }),
    );
    let empty = mlua::Lua::new();
    empty.set_interrupt(|_| Ok(mlua::VmState::Continue));
    let echunk = empty.load(LOOP).into_function().unwrap();
    let floor = summary(
        "tight loop, 100k steps, an empty interrupt (plain Luau): mlua's floor",
        time(200, || {
            black_box(echunk.call::<i64>(()).unwrap());
        }),
    );
    let (mut led, _) = editor("abc\n");
    let mut lhost = Host::new(Limits::default()).unwrap();
    lhost
        .load(
            &mut led,
            "loop",
            &format!("local ed = ... ed:command('loop', '', function() {LOOP} end)"),
        )
        .unwrap();
    let with = summary(
        "tight loop, 100k steps, interrupt set (a plugin command)",
        time(200, || run(&mut led, "loop")),
    );
    assert_eq!(lhost.take_error(), None);
    notes.push(format!(
        "interrupt overhead on a tight loop: {:.2}x at p50 (Stage 13a-1 target <= 1.5x)",
        with.p50 as f64 / bare.p50 as f64
    ));
    notes.push(format!(
        "of which mlua's callback alone: {:.2}x at p50",
        floor.p50 as f64 / bare.p50 as f64
    ));
    rows.push(bare);
    rows.push(floor);
    rows.push(with);

    // ---- M2: entries and calls ----
    let (mut ed, v) = editor("abc\n");
    let mut host = Host::new(Limits::default()).unwrap();
    host.load(&mut ed, "bench", COMMANDS).unwrap();
    ed.register_command("native-noop", Owner::CONFIG, "", |_, _| Effects::default())
        .unwrap();
    rows.push(summary(
        "native_command (run_named, Rust no-op)",
        time(SAMPLES, || run(&mut ed, "native-noop")),
    ));
    rows.push(summary(
        "entry_with_scope (run_named, script no-op)",
        time(SAMPLES, || run(&mut ed, "noop")),
    ));
    let per_call: Vec<u64> = time(SAMPLES / 20, || run(&mut ed, "calls-1000"))
        .into_iter()
        .map(|ns| ns / 1000)
        .collect();
    rows.push(summary("script_to_host (ed:revision, per call)", per_call));

    // A script hook on selection changes, delivered by a flush.
    let (mut hed, hv) = editor("abc\n");
    let mut hhost = Host::new(Limits::default()).unwrap();
    let select = |ed: &mut Editor, at: usize| {
        ed.set_selection(hv, Selection::point(at)).unwrap();
        black_box(ed.flush_events());
    };
    let mut at = 0;
    rows.push(summary(
        "selection + flush, no hook",
        time(SAMPLES, || {
            at ^= 1;
            select(&mut hed, at)
        }),
    ));
    hhost
        .load(
            &mut hed,
            "hook",
            "local ed = ... ed:on('selection', function() end)",
        )
        .unwrap();
    rows.push(summary(
        "selection + flush, script hook (no-op)",
        time(SAMPLES, || {
            at ^= 1;
            select(&mut hed, at)
        }),
    ));
    // Stage 12c (DECISIONS 145): a hook that reads its event tables.
    let (mut ted, tv) = editor("abc\n");
    let mut thost_tables = Host::new(Limits::default()).unwrap();
    thost_tables
        .load(
            &mut ted,
            "tables",
            "local ed = ... local n = 0 \
             ed:on('selection', function(ed, events) \
               for _, e in ipairs(events) do \
                 if e.kind == 'selection' and e.view ~= nil then n = n + 1 end \
               end \
             end)",
        )
        .unwrap();
    let mut tat = 0;
    rows.push(summary(
        "hook_event_tables (selection + flush, hook reads e.kind, e.view)",
        time(SAMPLES, || {
            tat ^= 1;
            ted.set_selection(tv, Selection::point(tat)).unwrap();
            black_box(ted.flush_events());
        }),
    ));
    // Stage 12c (DECISIONS 144): the step after each frame, with nothing
    // allocated since the last.
    thost_tables.collect();
    rows.push(summary(
        "gc_step_idle (one step, nothing to collect)",
        time(SAMPLES, || thost_tables.gc_step()),
    ));

    // ranges_bulk/10_000: 10 000 cursors read and set back.
    let text = "ab ".repeat(10_000);
    let (mut bed, bv) = editor(&text);
    let ranges = (0..10_000).map(|i| Range::point(3 * i));
    bed.set_selection(bv, Selection::new(ranges, 0).unwrap())
        .unwrap();
    let mut bhost = Host::new(Limits::default()).unwrap();
    bhost.load(&mut bed, "bulk", COMMANDS).unwrap();
    rows.push(summary(
        "ranges_bulk/10_000 (ranges + set_ranges)",
        time(200, || run(&mut bed, "ranges-roundtrip")),
    ));

    // propose_one_edit, against the native commit of the same edit: the
    // first byte replaced by itself, so the text and the cursor stay put
    // (an insert at 0 would push the cursor along one ever longer line,
    // and the editor's long-line layout after each commit would dominate).
    let (mut ped, pv) = editor("abc\n");
    let mut phost = Host::new(Limits::default()).unwrap();
    phost.load(&mut ped, "propose", COMMANDS).unwrap();
    ped.register_command("native-replace", Owner::CONFIG, "", move |ed, _| {
        let len = ed.view_document(pv).unwrap().1.text().byte_len();
        let changes = dragon_core::ChangeSet::from_edits(len, [(0..1, "a")]).unwrap();
        let _ = ed.commit(pv, Transaction::new(changes, None));
        Effects::default()
    })
    .unwrap();
    rows.push(summary(
        "native_replace_one (Rust command, commit)",
        time(SAMPLES / 4, || run(&mut ped, "native-replace")),
    ));
    rows.push(summary(
        "propose_one_edit (script command)",
        time(SAMPLES / 4, || run(&mut ped, "propose-one")),
    ));
    let _ = v;

    // ---- M7 in process: a typed key in insert mode, per plugin ----
    for (group, plugin) in [
        ("typed key (insert mode), no plugin", None),
        (
            "typed key (insert mode), standing.luau",
            Some(include_str!("../../../bench/plugins/standing.luau")),
        ),
        (
            "typed key (insert mode), churn.luau",
            Some(include_str!("../../../bench/plugins/churn.luau")),
        ),
    ] {
        let (mut ted, tv) =
            editor(&"    let value = compute(1, \"text\"); // note\n".repeat(25_000));
        ted.set_mode(tv, dragon_core::ModeId::INSERT);
        let mut thost = Host::new(Limits::default()).unwrap();
        if let Some(source) = plugin {
            thost.load(&mut ted, "typing", source).unwrap();
        }
        let key =
            dragon_core::Event::Key(dragon_core::KeyEvent::plain(dragon_core::KeyCode::Char('a')));
        let back =
            dragon_core::Event::Key(dragon_core::KeyEvent::plain(dragon_core::KeyCode::Backspace));
        let mut n = 0u32;
        rows.push(summary(
            group,
            time(SAMPLES, || {
                n += 1;
                black_box(ted.handle(if n % 2 == 1 { &key } else { &back }));
            }),
        ));
        assert_eq!(thost.take_error(), None, "{group}");
    }

    // ---- M3: the interrupt ----
    let mut quiet = Host::new(Limits::default()).unwrap();
    let (mut qed, _) = editor("abc\n");
    quiet.load(&mut qed, "loop", COMMANDS).unwrap();
    rows.push(summary(
        "interrupt_overhead: 100k-step loop, interrupt set",
        time(200, || run(&mut qed, "loop")),
    ));
    quiet.lua().remove_interrupt();
    rows.push(summary(
        "interrupt_overhead: 100k-step loop, no interrupt",
        time(200, || run(&mut qed, "loop")),
    ));

    let budget = Duration::from_millis(20);
    let mut strict = Host::new(Limits {
        command_budget: budget,
        ..Limits::default()
    })
    .unwrap();
    let (mut sed, _) = editor("abc\n");
    strict.load(&mut sed, "spin", COMMANDS).unwrap();
    for (group, name) in [
        ("interrupt latency past budget: pure loop", "spin"),
        ("interrupt latency past budget: host-calling loop", "poll"),
    ] {
        let mut late = Vec::new();
        for _ in 0..30 {
            let t = Instant::now();
            run(&mut sed, name);
            assert_eq!(strict.take_error(), Some(PluginError::Interrupted));
            late.push((t.elapsed().saturating_sub(budget)).as_nanos() as u64);
        }
        rows.push(summary(group, late));
    }

    // ---- M4: memory ----
    let mut mhost = Host::new(Limits::default()).unwrap();
    let (mut med, _) = editor("abc\n");
    mhost.collect();
    let empty = mhost.used_memory();
    notes.push(format!("VM heap, no plugin: {empty} bytes"));
    for (name, source) in [
        (
            "standing.luau",
            include_str!("../../../bench/plugins/standing.luau"),
        ),
        (
            "churn.luau",
            include_str!("../../../bench/plugins/churn.luau"),
        ),
    ] {
        mhost.collect();
        let before = mhost.used_memory();
        mhost.load(&mut med, name, source).unwrap();
        mhost.collect();
        notes.push(format!(
            "used_memory per plugin, {name}: {} bytes",
            mhost.used_memory() - before
        ));
        mhost.unload(&mut med, name);
    }

    // ---- M6: live redefinition, 1000 reloads of a bound command ----
    let mut rhost = Host::new(Limits::default()).unwrap();
    let (mut red, _) = editor("abc\n");
    let source = |n: u32| {
        format!("local ed = ... ed:command('x', '', function(ed) ed:notify('body {n}') end)")
    };
    rhost.load(&mut red, "redefined", &source(0)).unwrap();
    rhost.collect();
    let baseline = rhost.used_memory();
    let slots = red.registry_slots();
    let t = Instant::now();
    for n in 1..=1000 {
        rhost.reload(&mut red, "redefined", &source(n)).unwrap();
        run(&mut red, "x");
        assert_eq!(red.message(), format!("body {n}"), "the newest body runs");
    }
    let took = t.elapsed();
    rhost.collect();
    notes.push(format!(
        "M6: 1000 reloads + runs in {took:?} ({:?} each); used_memory {baseline} -> {} bytes; registry slots {:?} -> {:?}",
        took / 1000,
        rhost.used_memory(),
        slots,
        red.registry_slots()
    ));

    // ---- G3 (Stage 13 gate): VM memory over 10 000 operator keys ----
    {
        let (mut ged, gv) = editor(&"one two three four five six seven eight\n".repeat(5_000));
        let mut ghost = Host::new(Limits::default()).unwrap();
        ghost
            .load(
                &mut ged,
                "operator",
                include_str!("../../../bench/plugins/operator.luau"),
            )
            .unwrap();
        ghost
            .load(
                &mut ged,
                "churn",
                include_str!("../../../bench/plugins/churn.luau"),
            )
            .unwrap();
        ghost.collect();
        let start = ghost.used_memory();
        let keys = dragon_core::parse_sequence("d w").unwrap();
        for _ in 0..5_000 {
            for k in &keys {
                black_box(ged.handle(&dragon_core::Event::Key(*k)));
            }
        }
        assert_eq!(ghost.take_error(), None);
        let edited = ged.view_document(gv).unwrap().1.text().byte_len();
        ghost.collect();
        notes.push(format!(
            "G3: used_memory {start} -> {} bytes after 10000 operator keys (operator + churn) and a full collection ({} bytes of text left)",
            ghost.used_memory(),
            edited
        ));
    }

    println!(
        "{:<54} {:>8} {:>10} {:>10} {:>12}",
        "group (ns)", "samples", "p50", "p99", "max"
    );
    let mut json = std::env::var_os("DRAGON_BENCH_JSON")
        .map(|p| std::fs::File::create(p).expect("create JSON output"));
    for r in &rows {
        println!(
            "{:<54} {:>8} {:>10} {:>10} {:>12}",
            r.group, r.samples, r.p50, r.p99, r.max
        );
        if let Some(f) = json.as_mut() {
            writeln!(
                f,
                r#"{{"group":"{}","samples":{},"p50_ns":{},"p99_ns":{},"max_ns":{}}}"#,
                r.group, r.samples, r.p50, r.p99, r.max
            )
            .unwrap();
        }
    }
    for n in &notes {
        println!("{n}");
    }
}
