//! File access through grants, and file watching.

use super::*;

#[test]
fn open_needs_an_open_grant_and_files_need_fs_grants() {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(t.join("ok")).unwrap();
    fs::create_dir_all(t.join("no")).unwrap();
    fs::write(t.join("ok/f.txt"), "f").unwrap();
    fs::write(t.join("no/g.txt"), "g").unwrap();
    let plugin = t.join("p.luau");
    fs::write(
        &plugin,
        format!(
            r#"local ed = ...
            ed:command("go", "", function(ed)
                ed:task(function(ed)
                    local entries = ed:fs_list("{t}")
                    local _, refused = ed:fs_write("{t}/x", "x")
                    local ok = ed:open("{t}/ok/f.txt", {{ target = "vsplit" }})
                    local _, no = ed:open("{t}/no/g.txt")
                    ed:notify(#entries .. "|" .. tostring(ok) .. "|" .. refused .. "|" .. no)
                end)
            end)"#,
            t = t.display()
        ),
    )
    .unwrap();
    let mut ed = editor();
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [\"fs.read:{t}\", \"open:{t}/ok\"]\n",
            plugin.display(),
            t = t.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    ed.run_named("go", &Context::default());
    let opened = pump(&mut ed, &mut plugins);
    let message = ed.message().to_owned();
    let parts: Vec<&str> = message.split('|').collect();
    assert_eq!(parts[0], "3", "ok, no and p.luau: {message}");
    assert_eq!(parts[1], "true", "{message}");
    assert!(
        parts[2].starts_with(&format!("plugin p may not write {}/x", t.display())),
        "{message}"
    );
    assert!(
        parts[3].starts_with(&format!("plugin p may not open {}/no/g.txt", t.display()))
            && parts[3].contains("add \"open:"),
        "{message}"
    );
    assert_eq!(opened, [t.join("ok/f.txt")], "only the granted one opens");
}

fn watch_session(
    script: &str,
    allow: &str,
) -> (tempfile::TempDir, PathBuf, Editor, Plugins, WatchRx) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(t.join("w")).unwrap();
    let plugin = t.join("p.luau");
    fs::write(&plugin, script.replace("$DIR", &t.display().to_string())).unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [{}]\n",
            plugin.display(),
            allow.replace("$DIR", &t.display().to_string())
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
    plugins.set_watcher(
        crate::watch::Watcher::spawn(move |o, id, events| tx.send((o, id, events)).is_ok())
            .unwrap(),
    );
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    pump(&mut ed, &mut plugins);
    (dir, t, ed, plugins, rx)
}

/// Writes `file` until a batch arrives (the watch is added on its
/// thread), and hands it to the plugin.
fn next_batch(ed: &mut Editor, plugins: &mut Plugins, rx: &WatchRx, file: &Path) {
    for _ in 0..50 {
        fs::write(file, "x").unwrap();
        if let Ok((o, id, events)) = rx.recv_timeout(Duration::from_millis(100)) {
            plugins.watch_event(o, id, events);
            pump(ed, plugins);
            return;
        }
    }
    panic!("no watch event");
}

const WATCHER: &str = r#"local ed = ...
    LOG = {}
    ed:command("go", "", function(ed)
        W = ed:watch("$DIR/w", function(ed, events)
            for _, e in events do
                table.insert(LOG, e.kind .. ":" .. (e.path:match("[^/]+$") or e.path) .. (e.error and (":" .. e.error) or ""))
            end
        end)
    end)
    ed:command("out", "", function(ed) ed:notify(table.concat(LOG, ",")) end)
    ed:command("stop", "", function(ed) W:cancel(); ed:notify(tostring(W:active())) end)
    ed:command("many", "", function(ed)
        local ok, e = pcall(function()
            for i = 1, 65 do ed:watch("$DIR/w", function() end) end
        end)
        ed:notify(tostring(e):match("watch: [^\n]*") or tostring(e))
    end)"#;

#[test]
fn a_watch_calls_its_function_with_the_batch() {
    let (_dir, t, mut ed, mut plugins, rx) = watch_session(WATCHER, "\"fs.read:$DIR\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    next_batch(&mut ed, &mut plugins, &rx, &t.join("w/a"));
    ed.run_named("out", &Context::default());
    // A batch is what one read of the descriptor found: under load the
    // create can be read before the write's change is queued, which then
    // comes as the next batch.
    if ed.message() == "create:a" {
        let (o, id, events) = rx
            .recv_timeout(Duration::from_secs(5))
            .expect("the write's change");
        plugins.watch_event(o, id, events);
        pump(&mut ed, &mut plugins);
        ed.run_named("out", &Context::default());
    }
    // The first write may come before the watch is added: a change at
    // least (create and change together when both are seen).
    let log = ed.message().to_owned();
    assert!(log == "change:a" || log == "create:a,change:a", "{log}");
}

#[test]
fn watch_needs_fs_read() {
    let (_dir, _t, mut ed, mut plugins, _rx) = watch_session(WATCHER, "\"fs.read:$DIR/elsewhere\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.run_named("out", &Context::default());
    assert!(
        ed.message().starts_with("error:w:plugin p may not read"),
        "{}",
        ed.message()
    );
}

#[test]
fn cancel_and_unload_stop_watches_and_the_limit_holds() {
    let (_dir, t, mut ed, mut plugins, rx) = watch_session(WATCHER, "\"fs.read:$DIR\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    next_batch(&mut ed, &mut plugins, &rx, &t.join("w/a"));
    ed.run_named("stop", &Context::default());
    assert_eq!(ed.message(), "false");
    pump(&mut ed, &mut plugins);
    std::thread::sleep(Duration::from_millis(100));
    while rx.try_recv().is_ok() {}
    fs::write(t.join("w/b"), "1").unwrap();
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "cancelled"
    );
    ed.run_named("many", &Context::default());
    assert_eq!(ed.message(), "watch: at most 64 per plugin");
    pump(&mut ed, &mut plugins);
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Unload { name: "p".into() },
    );
    std::thread::sleep(Duration::from_millis(100));
    while rx.try_recv().is_ok() {}
    fs::write(t.join("w/c"), "1").unwrap();
    assert!(
        rx.recv_timeout(Duration::from_millis(300)).is_err(),
        "unloaded: none of its 64"
    );
}
