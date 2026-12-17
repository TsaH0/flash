//! `:lua`, syntax nodes and a plugin's data directory.

use super::*;

#[test]
fn a_task_reads_the_syntax_node_with_its_parents() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("p");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"p\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        ed:command("node", "", function(ed)
            ed:task(function(ed)
                local n = ed:syntax_node(ed:focus(), 18)
                local kinds = {}
                while n do
                    kinds[#kinds + 1] = n.kind .. "@" .. n.start
                    n = n.parent
                end
                ed:notify(table.concat(kinds, " < "))
            end)
        end)"#,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    let doc = ed.open(
        Text::from("fn a(x: u8) {\n    x;\n}\n"),
        Some("a.rs".into()),
    );
    ed.open_view(doc).unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("node", &Context::default());
    // The worker, played here: syntax jobs, then the plugin's turn.
    let mut syntax = flash_syntax::Syntax::new();
    let mut state = None;
    let cancel = std::sync::atomic::AtomicBool::new(false);
    for _ in 0..16 {
        plugins.resume_due(&mut ed);
        for r in ed.take_requests() {
            if let flash_core::Request::Syntax(job) = r
                && let Some(done) = syntax.run(&mut state, job, &cancel)
            {
                ed.syntax_done(done);
            }
        }
    }
    assert_eq!(
        ed.message(),
        "identifier@18 < expression_statement@18 < block@12 < function_item@0 < source_file@0"
    );
}

#[test]
fn a_plugin_keeps_files_in_its_own_data_directory_without_a_grant() {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let plugin = t.join("p.luau");
    fs::write(
        &plugin,
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local own = ed:data_dir()
                local file = path.join(own, "state.json")
                local wrote = ed:fs_write(file, json.encode({ n = 1 }))
                local back = json.decode(ed:fs_read(file))
                local other = path.join(path.parent(own), "q", "x")
                local _, refused = ed:fs_write(other, "x")
                ed:notify(tostring(wrote) .. " " .. back.n .. " " .. tostring(refused))
            end)
        end)"#,
    )
    .unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = []\n",
            plugin.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("share/Trash"),
    });
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    let msg = ed.message().to_owned();
    assert!(msg.starts_with("true 1 plugin p may not"), "{msg}");
    assert_eq!(
        fs::read_to_string(t.join("share/flash/plugins/p/state.json")).unwrap(),
        r#"{"n":1}"#
    );
}

#[test]
fn lua_evaluates_as_the_user_and_refuses_plugins() {
    let (mut ed, mut plugins) = started(None);
    let lua = |ed: &mut Editor, plugins: &mut Plugins, code: &str| -> String {
        ed.run_named(
            "lua",
            &Context {
                arg: Some(code),
                ..Context::default()
            },
        );
        pump(ed, plugins);
        ed.message().to_owned()
    };
    assert_eq!(lua(&mut ed, &mut plugins, "1 + 2"), "3");
    assert_eq!(lua(&mut ed, &mut plugins, "x = 5"), "ok");
    assert_eq!(lua(&mut ed, &mut plugins, "x * 2, 'a'"), "10\ta");
    assert_eq!(lua(&mut ed, &mut plugins, "{1, 2}"), "[1,2]");
    assert_eq!(lua(&mut ed, &mut plugins, "ed:line_count(ed:focus())"), "1");
    assert!(
        lua(&mut ed, &mut plugins, "error('boom')").contains("boom"),
        "{}",
        ed.message()
    );
    // Typed on the command line too.
    keys(&mut ed, &mut plugins, ": l u a space 4 0 + 2 ret");
    assert_eq!(ed.message(), "42");
    // A plugin may not.
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Load {
            path: {
                let dir = std::env::temp_dir().join(format!("flash-lua-{}", std::process::id()));
                fs::create_dir_all(&dir).unwrap();
                let p = dir.join("sneaky.luau");
                fs::write(
                    &p,
                    "local ed = ...\ned:command('sneak', '', function(ed) ed:run('lua', 'x') end)",
                )
                .unwrap();
                p
            },
        },
    );
    ed.run_named("sneak", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(
        ed.message().contains("may not evaluate code"),
        "{}",
        ed.message()
    );
}
