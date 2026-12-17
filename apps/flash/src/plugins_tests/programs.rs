//! Running programs: `ed:run{cmd}` and `ed:spawn` jobs.

use super::*;

#[test]
fn a_task_runs_a_granted_program_and_a_command_still_runs() {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let plugin = t.join("p.luau");
    fs::write(
        &plugin,
        r#"local ed = ...
        ed:command("hello", "", function(ed) HELLO = "cmd" end)
        ed:command("go", "", function(ed)
            local ok, e = pcall(ed.run, ed, { cmd = { "sh" } })
            OUTSIDE = tostring(e):match("only in a task") or tostring(e)
            ed:task(function(ed)
                local r = ed:run({ cmd = { "sh", "-c", "cat; echo $0", "x" }, stdin = "in:" })
                local _, no = ed:run({ cmd = { "ls" } })
                ed:run("hello")
                ed:notify(OUTSIDE .. "|" .. r.code .. "|" .. r.stdout .. "|" .. no .. "|" .. tostring(HELLO))
            end)
        end)"#,
    )
    .unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [\"run:sh\", \"fs.read:{}\"]\n",
            plugin.display(),
            t.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        ed.message(),
        "only in a task|0|in:x\n|plugin p may not run ls: add \"run:ls\" to [plugins.p] allow|cmd",
        "ed:run(name) is still a command, at once"
    );
}

/// A session whose plugin `p` (granted `run:sh` and reads of its
/// directory) runs `source`, with a real job runner; and the job events'
/// channel.
fn job_session(
    source: &str,
) -> (
    tempfile::TempDir,
    Editor,
    Plugins,
    std::sync::mpsc::Receiver<(Owner, u64, flash_core::procjob::JobEvent)>,
) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let plugin = t.join("p.luau");
    fs::write(&plugin, source).unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [\"run:sh\", \"fs.read:{}\"]\n",
            plugin.display(),
            t.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_jobs(crate::procs::Jobs::new(move |o, id, e| {
        tx.send((o, id, e)).is_ok()
    }));
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    (dir, ed, plugins, rx)
}

#[test]
fn a_job_reads_its_stdin_and_sends_its_output_then_exits() {
    let (_d, mut ed, mut plugins, rx) = job_session(
        r#"local ed = ...
        OUT = ""
        ed:command("go", "", function(ed)
            J = ed:spawn({
                cmd = { "sh", "-c", "while read l; do echo \"got $l\"; done; exit 4" },
                on_stdout = function(ed, s) OUT = OUT .. s end,
                on_exit = function(ed, code, signal, err)
                    ed:notify("exit " .. tostring(code) .. " " .. OUT)
                end,
            })
            J:write("a\n")
            J:write("b\n")
            J:close_stdin()
        end)"#,
    );
    ed.run_named("go", &Context::default());
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().starts_with("exit")
    });
    assert_eq!(ed.message(), "exit 4 got a\ngot b\n");
}

#[test]
fn a_job_is_killed_by_kill_and_by_unload_and_capped() {
    let (_d, mut ed, mut plugins, rx) = job_session(
        r#"local ed = ...
        ed:command("go", "", function(ed)
            K = ed:spawn({
                cmd = { "sh", "-c", "sleep 30" },
                on_exit = function(ed, code, signal) ed:notify("signal " .. tostring(signal)) end,
            })
        end)
        ed:command("kill", "", function(ed) K:kill() end)
        ed:command("many", "", function(ed)
            for i = 1, 8 do ed:spawn({ cmd = { "sh", "-c", "sleep 30" } }) end
            local ok, e = pcall(ed.spawn, ed, { cmd = { "sh" } })
            ed:notify(tostring(e):match("at most 8 jobs") or tostring(e))
        end)
        ed:command("bad", "", function(ed)
            ed:spawn({ cmd = { "ls" }, on_exit = function(ed, c, s, err) ed:notify(err) end })
        end)"#,
    );
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.run_named("kill", &Context::default());
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().starts_with("signal")
    });
    assert_eq!(ed.message(), "signal 9");
    ed.run_named("bad", &Context::default());
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().contains("may not run ls")
    });
    ed.run_named("many", &Context::default());
    assert_eq!(ed.message(), "at most 8 jobs");
    pump(&mut ed, &mut plugins);
    let owner = plugins.host().unwrap().owner("p").unwrap();
    let jobs_running = |plugins: &Plugins| plugins.jobs.as_ref().unwrap().running(owner);
    let start = std::time::Instant::now();
    while jobs_running(&plugins) < 8 {
        assert!(start.elapsed() < Duration::from_secs(5));
        std::thread::sleep(Duration::from_millis(5));
    }
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Unload { name: "p".into() },
    );
    let start = std::time::Instant::now();
    while jobs_running(&plugins) > 0 {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "unload kills its jobs"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn without_a_job_runner_spawn_says_why() {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let plugin = t.join("p.luau");
    fs::write(
        &plugin,
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:spawn({ cmd = { "sh" }, on_exit = function(ed, c, s, err) ed:notify(err) end })
        end)"#,
    )
    .unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [\"run:sh\", \"fs.read:{}\"]\n",
            plugin.display(),
            t.display()
        )),
    );
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(
        ed.message().contains("a replay runs no jobs"),
        "{}",
        ed.message()
    );
}
