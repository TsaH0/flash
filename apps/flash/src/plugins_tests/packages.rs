//! Bundled, lazy, disabled and on-disk packages.

use super::*;

fn owner_of(ed: &Editor, command: &str) -> Option<String> {
    let id = ed.commands().id(command)?;
    let owner = ed.commands().info(id)?.owner;
    ed.owner_name(owner).map(str::to_owned)
}

#[test]
fn a_lazy_package_loads_on_its_first_command() {
    let (mut ed, mut plugins) = started(None);
    assert!(plugins.host().is_none(), "no VM until it is used");
    assert_eq!(owner_of(&ed, "hello").as_deref(), Some("hello-stub"));
    ed.run_named(
        "hello",
        &Context {
            arg: Some("you"),
            ..Context::default()
        },
    );
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "hi you", "ran with the stub's argument");
    assert_eq!(owner_of(&ed, "hello").as_deref(), Some("hello"));
    assert!(plugins.host().unwrap().names().any(|n| n == "hello"));
    // Its bundled default grants apply.
    let owner = plugins.host().unwrap().owner("hello").unwrap();
    assert!(ed.plugin_grants(owner).default);
    // Its manifest key runs the loaded command.
    ed.notify("");
    for k in flash_core::parse_sequence("F9").unwrap() {
        ed.handle(&flash_core::Event::Key(k));
    }
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "hi");
}

/// Bundled plugins under the plugin folder `dir`.
fn started_with_folder(dir: &Path) -> (Editor, Plugins) {
    let mut ed = editor();
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let mut plugins = Plugins::default();
    plugins.set_plugin_dir(Some(dir.to_owned()));
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (ed, plugins)
}

fn write_hello(dir: &Path, greeting: &str) {
    let pkg = dir.join("hello");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("plugin.toml"),
        "name = \"hello\"\napi = 1\ncommands = [[\"hello\", \"Say hi\"]]\nkeys = [[\"normal\", \"F8\", \"hello\"]]\n",
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        format!(
            "local ed = ...\ned:command(\"hello\", \"Say hi\", function(ed) ed:notify(\"{greeting}\") end)\n"
        ),
    )
    .unwrap();
}

/// A bundled plugin's copy in the plugin folder is run instead of the
/// compiled-in one: still lazy, with its manifest's keys and its default
/// grants; `:plugin-reload` reads the folder again ("add all plugins to a
/// folder so I can change them").
#[test]
fn a_bundled_plugins_folder_copy_replaces_it_lazily_and_reloads() {
    let dir = tempfile::tempdir().unwrap();
    write_hello(dir.path(), "hello from the folder");
    let (mut ed, mut plugins) = started_with_folder(dir.path());
    assert!(plugins.host().is_none(), "no VM until it is used");
    assert_eq!(owner_of(&ed, "hello").as_deref(), Some("hello-stub"));
    for k in flash_core::parse_sequence("F8").unwrap() {
        ed.handle(&flash_core::Event::Key(k));
    }
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "hello from the folder");
    let owner = plugins.host().unwrap().owner("hello").unwrap();
    assert!(ed.plugin_grants(owner).default, "its default grants apply");
    write_hello(dir.path(), "edited");
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Reload {
            name: "hello".into(),
        },
    );
    ed.run_named("hello", &Context::default());
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "edited");
    // Plugins with no copy there are the compiled-in ones.
    assert_eq!(owner_of(&ed, "broken").as_deref(), Some("broken-stub"));
}

/// A copy that does not load as a package leaves the compiled-in plugin,
/// and says why.
#[test]
fn a_broken_folder_copy_falls_back_to_the_compiled_in_plugin() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("hello");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"other\"\napi = 1\n").unwrap();
    let (mut ed, mut plugins) = started_with_folder(dir.path());
    assert!(ed.message().contains("hello"), "{}", ed.message());
    ed.run_named("hello", &Context::default());
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "hi");
}

#[test]
fn the_plugin_folder_is_under_the_config_directory() {
    use std::ffi::OsString;
    assert_eq!(
        crate::plugins::plugin_dir_from(Some(OsString::from("/x")), Some(OsString::from("/h"))),
        Some(PathBuf::from("/x/flash/plugins"))
    );
    assert_eq!(
        crate::plugins::plugin_dir_from(Some(OsString::new()), Some(OsString::from("/h"))),
        Some(PathBuf::from("/h/.config/flash/plugins"))
    );
    assert_eq!(crate::plugins::plugin_dir_from(None, None), None);
}

#[test]
fn a_lazy_packages_key_loads_it() {
    let (mut ed, mut plugins) = started(None);
    for k in flash_core::parse_sequence("F9").unwrap() {
        ed.handle(&flash_core::Event::Key(k));
    }
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "hi");
}

#[test]
fn unloading_a_bundled_package_makes_it_lazy_again() {
    let (mut ed, mut plugins) = started(None);
    ed.run_named("hello", &Context::default());
    plugins.serve_startup(&mut ed);
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Unload {
            name: "hello".into(),
        },
    );
    assert_eq!(owner_of(&ed, "hello").as_deref(), Some("hello-stub"));
    ed.run_named("hello", &Context::default());
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "hi");
    // A reload keeps its key working.
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Reload {
            name: "hello".into(),
        },
    );
    ed.notify("");
    for k in flash_core::parse_sequence("F9").unwrap() {
        ed.handle(&flash_core::Event::Key(k));
    }
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "hi");
}

#[test]
fn a_lazy_package_that_fails_to_load_keeps_its_stub() {
    let (mut ed, mut plugins) = started(None);
    ed.run_named("broken", &Context::default());
    plugins.serve_startup(&mut ed);
    assert!(ed.message().contains("it broke"), "{}", ed.message());
    assert_eq!(owner_of(&ed, "broken").as_deref(), Some("broken-stub"));
}

#[test]
fn only_the_bundled_plugins_listed_are_registered() {
    let (ed, _) = started(Some("[plugins]\nonly = [\"agent\", \"hello\"]\n"));
    assert!(ed.commands().id("hello").is_some());
    assert!(ed.commands().id("agent").is_some(), "off by default");
    assert!(ed.commands().id("explorer").is_none());
}

#[test]
fn a_disabled_bundled_plugin_is_not_registered() {
    let (ed, _) = started(Some("[plugins]\ndisabled = [\"hello\"]\n"));
    assert_eq!(owner_of(&ed, "hello"), None);
}

/// The agent and mail plugins are off unless the config turns them on
/// (`[plugins] enabled = [...]`); the others stay on.
#[test]
fn agent_and_mail_are_off_until_enabled() {
    let (ed, _) = started(None);
    assert_eq!(owner_of(&ed, "agent"), None);
    assert_eq!(owner_of(&ed, "mail"), None);
    assert_eq!(owner_of(&ed, "git").as_deref(), Some("git-stub"));
    let (ed, _) = started(Some("[plugins]\nenabled = [\"agent\", \"mail\"]\n"));
    assert_eq!(owner_of(&ed, "agent").as_deref(), Some("agent-stub"));
    assert_eq!(owner_of(&ed, "mail").as_deref(), Some("mail-stub"));
}

#[test]
fn a_user_plugin_of_a_bundled_name_replaces_it_without_defaults() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("hello.luau");
    fs::write(
        &path,
        r#"local ed = ... ed:command("hello", "", function(ed) ed:notify("mine") end)"#,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path });
    ed.run_named("hello", &Context::default());
    plugins.serve_startup(&mut ed);
    assert_eq!(ed.message(), "mine");
    let owner = plugins.host().unwrap().owner("hello").unwrap();
    let g = ed.plugin_grants(owner);
    assert!(g.caps.is_empty() && !g.default, "{g:?}");
}

#[test]
fn a_package_directory_loads_with_its_modules() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("greet");
    fs::create_dir_all(pkg.join("lib")).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"greet\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ... local w = require("./lib/word")
        ed:command("greet", "", function(ed) ed:notify(w) end)"#,
    )
    .unwrap();
    fs::write(pkg.join("lib/word.luau"), "return 'hey'").unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Load { path: pkg.clone() },
    );
    ed.run_named("greet", &Context::default());
    assert_eq!(ed.message(), "hey");
    // Reload reads the directory again.
    fs::write(pkg.join("lib/word.luau"), "return 'ho'").unwrap();
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Reload {
            name: "greet".into(),
        },
    );
    ed.run_named("greet", &Context::default());
    assert_eq!(ed.message(), "ho");
    // A manifest naming another plugin is refused.
    let other = dir.path().join("other");
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("plugin.toml"), "name = \"x\"\napi = 1\n").unwrap();
    fs::write(other.join("init.luau"), "").unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: other });
    assert!(ed.message().contains("names \"x\""), "{}", ed.message());
}

#[test]
fn plugins_start_from_the_working_directory_after_a_cd() {
    // `path.start()`, `.` grants and a run's default `cwd` follow `:cd`: a
    // terminal opened after it starts there.
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(top.join("sub")).unwrap();
    fs::write(
        top.join("init.luau"),
        r#"local ed = ... ed:command("where", "", function(ed) ed:notify(path.start()) end)"#,
    )
    .unwrap();
    let mut ed = editor();
    ed.set_working_dir(Some(top.clone()));
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: top.clone(),
        start: top.clone(),
        trash: top.join(".trash"),
    });
    plugins.load_init(&mut ed, Some(&top.join("init.luau")));
    ed.dir_changed(Ok(top.join("sub")));
    plugins.sync_working_dir(&ed);
    assert_eq!(plugins.places().start, top.join("sub"));
    ed.run_named("where", &Context::default());
    assert_eq!(ed.message(), top.join("sub").display().to_string());
}
