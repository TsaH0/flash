//! The plugin host in the app (Stage 12c T4).

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Duration;

use flash_core::{Context, Editor, Owner, PluginOp, Scope, Text};

use super::*;

fn editor() -> Editor {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    ed
}

#[test]
fn init_path_prefers_the_cli() {
    assert_eq!(
        init_path_from(
            Some("x.luau".into()),
            Some("/xdg".into()),
            Some("/h".into())
        ),
        Some(PathBuf::from("x.luau"))
    );
}

#[test]
fn init_path_follows_xdg_then_home() {
    assert_eq!(
        init_path_from(None, Some("/xdg".into()), Some("/h".into())),
        Some(PathBuf::from("/xdg/flash/init.luau"))
    );
    assert_eq!(
        init_path_from(None, Some("".into()), Some("/h".into())),
        Some(PathBuf::from("/h/.config/flash/init.luau"))
    );
    assert_eq!(init_path_from(None, None, None), None);
}

#[test]
fn limits_follow_the_options() {
    let mut ed = editor();
    assert_eq!(limits_from(&ed), flash_plugin::Limits::default());
    for (name, value) in [
        ("plugin-memory-mib", "32"),
        ("plugin-command-ms", "5"),
        ("plugin-hook-ms", "2"),
    ] {
        ed.set_option_text(Scope::Global, name, value).unwrap();
    }
    assert_eq!(
        limits_from(&ed),
        flash_plugin::Limits {
            memory: 32 << 20,
            command_budget: Duration::from_millis(5),
            hook_budget: Duration::from_millis(2),
        }
    );
}

#[test]
fn a_missing_init_script_makes_no_vm() {
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(Path::new("/nonexistent/flash/init.luau")));
    assert!(plugins.host().is_none());
    assert_eq!(ed.message(), "");
    plugins.load_init(&mut ed, None);
    assert!(plugins.host().is_none());
}

#[test]
fn a_broken_init_script_is_reported() {
    let dir = tempfile::tempdir().unwrap();
    let init = dir.path().join("init.luau");
    for (source, says) in [
        ("local x = ", "init: cannot load:"),
        ("error('nope')", "init: "),
        ("while true do end", "init: interrupted"),
    ] {
        fs::write(&init, source).unwrap();
        let mut ed = editor();
        let mut plugins = Plugins::default();
        plugins.load_init(&mut ed, Some(&init));
        assert!(ed.message().starts_with(says), "{source}: {}", ed.message());
        assert_eq!(
            plugins.host().map(|h| h.names().count()),
            Some(0),
            "{source}"
        );
    }
}

#[test]
fn init_loads_its_plugins_through_serve() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("init.luau"),
        r#"local ed = ... ed:load_plugin("p.luau")"#,
    )
    .unwrap();
    fs::write(
        dir.path().join("p.luau"),
        r#"local ed = ... ed:command("p-hello", "", function(ed) ed:notify("hi") end)"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(&dir.path().join("init.luau")));
    for request in ed.take_requests() {
        if let flash_core::Request::Plugin { by, op } = request {
            plugins.serve(&mut ed, by, op);
        }
    }
    ed.run_named("p-hello", &Context::default());
    assert_eq!(ed.message(), "hi");
}

#[test]
fn listing_or_unloading_with_no_vm_makes_none() {
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::List);
    assert_eq!(ed.message(), "no plugins loaded");
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Unload { name: "x".into() },
    );
    assert_eq!(ed.message(), "no plugin \"x\"");
    assert!(plugins.host().is_none());
}

#[test]
fn reload_through_the_app_reads_the_edited_file() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("init.luau"),
        r#"local ed = ... ed:load_plugin("p.luau")"#,
    )
    .unwrap();
    let p = dir.path().join("p.luau");
    fs::write(
        &p,
        r#"local ed = ... ed:command("v", "", function(ed) ed:notify("1") end)"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(&dir.path().join("init.luau")));
    let serve = |plugins: &mut Plugins, ed: &mut Editor| {
        for request in ed.take_requests() {
            if let flash_core::Request::Plugin { by, op } = request {
                plugins.serve(ed, by, op);
            }
        }
    };
    serve(&mut plugins, &mut ed);
    fs::write(
        &p,
        r#"local ed = ... ed:command("v", "", function(ed) ed:notify("2") end)"#,
    )
    .unwrap();
    ed.run_named(
        "plugin-reload",
        &Context {
            arg: Some("p"),
            ..Context::default()
        },
    );
    serve(&mut plugins, &mut ed);
    assert_eq!(ed.message(), "reloaded p");
    ed.run_named("v", &Context::default());
    assert_eq!(ed.message(), "2");
}

#[test]
fn reload_when_its_load_message_is_still_showing() {
    let dir = tempfile::tempdir().unwrap();
    fs::write(
        dir.path().join("init.luau"),
        r#"local ed = ... ed:load_plugin("p.luau")"#,
    )
    .unwrap();
    let p = dir.path().join("p.luau");
    fs::write(
        &p,
        r#"local ed = ... ed:notify("hi") ed:command("v", "", function(ed) ed:notify("1") end)"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(&dir.path().join("init.luau")));
    let serve = |plugins: &mut Plugins, ed: &mut Editor| {
        let mut fx = flash_core::Effects::default();
        for request in ed.take_requests() {
            if let flash_core::Request::Plugin { by, op } = request {
                fx = fx.or(plugins.serve(ed, by, op));
            }
        }
        fx
    };
    serve(&mut plugins, &mut ed);
    assert_eq!(ed.message(), "hi");
    fs::write(
        &p,
        r#"local ed = ... ed:notify("hi") ed:command("v", "", function(ed) ed:notify("2") end)"#,
    )
    .unwrap();
    ed.run_named(
        "plugin-reload",
        &Context {
            arg: Some("p"),
            ..Context::default()
        },
    );
    let fx = serve(&mut plugins, &mut ed);
    assert!(fx.needs_redraw(), "{fx:?}");
    ed.run_named("v", &Context::default());
    assert_eq!(ed.message(), "2");
}

// ---- Stage 13a-2 T4: bundled, lazy, disabled, packages from disk ----

/// An editor that knows the bundled plugins, with `config` applied, and
/// its plugins started (no init script).
fn started(config: Option<&str>) -> (Editor, Plugins) {
    let mut ed = editor();
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", config);
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (ed, plugins)
}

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

/// Bundled plugins under the plugin folder `dir` (owner 2026-12-03).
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
/// grants; `:plugin-reload` reads the folder again (owner 2026-12-03:
/// "add all plugins to a folder so I can change them").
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

// ---- Stage 13a-2 T6: files and opening files through grants ----

/// Serves plugin work until none is left: resumes, file requests (here,
/// at once), plugin requests; returns the opens queued.
fn pump(ed: &mut Editor, plugins: &mut Plugins) -> Vec<PathBuf> {
    let mut opened = Vec::new();
    // Each round serves one wait of each task; it stops when none is left.
    for _ in 0..1024 {
        plugins.resume_due(ed);
        let mut any = false;
        for r in ed.take_requests() {
            match r {
                flash_core::Request::PluginIo { by, ticket, op } => {
                    any = true;
                    plugins.serve_io(ed, by, ticket, op, None);
                }
                flash_core::Request::Plugin { by, op } => {
                    any = true;
                    plugins.serve(ed, by, op);
                }
                flash_core::Request::Open { path, .. } => opened.push(path),
                // The I/O worker's reload, played here (Stage 14a).
                flash_core::Request::Reload { doc, path, force } => {
                    any = true;
                    let loaded = flash_core::file::load(&path);
                    ed.reloaded(doc, path, force, loaded);
                }
                // Saves written here, as the I/O worker would (Stage 13e).
                r @ flash_core::Request::Save { .. } => {
                    any = true;
                    crate::requests::execute(
                        ed,
                        r,
                        &mut Vec::new(),
                        &crate::requests::Settings::default(),
                    )
                    .unwrap();
                }
                // The terminal host, as the main loop routes it (13d-2).
                flash_core::Request::TerminalInput { doc, bytes } => {
                    plugins.terminal_write(doc, bytes);
                }
                flash_core::Request::TerminalClose { doc } => plugins.terminal_close(doc),
                // The picker worker, played here (Stage 13c D5).
                flash_core::Request::PickerMatch(job) => {
                    any = true;
                    if let Some(done) = crate::picker::run_match(&job) {
                        ed.picker_matched(done);
                    }
                }
                _ => {}
            }
        }
        if !any && !plugins.has_work(ed) {
            break;
        }
    }
    opened
}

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

// ---- Stage 13a-2 T7: the explorer, driven without a terminal ----

/// An editor showing `<home>/d/f.rs`, its plugins started with `home` as
/// the home directory (so the explorer's default grants cover it).
fn explorer_session(home: &Path, config: Option<&str>) -> (Editor, Plugins) {
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", config);
    assert_eq!(ed.config_errors(), []);
    let file = home.join("d/f.rs");
    let doc = ed.open(
        Text::from(fs::read_to_string(&file).unwrap().as_str()),
        Some(file),
    );
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: home.to_owned(),
        start: home.to_owned(),
        trash: home.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    (ed, plugins)
}

fn keys(ed: &mut Editor, plugins: &mut Plugins, notation: &str) -> Vec<PathBuf> {
    let mut opened = Vec::new();
    for k in flash_core::parse_sequence(notation).unwrap() {
        ed.handle(&flash_core::Event::Key(k));
        opened.extend(pump(ed, plugins));
    }
    opened
}

/// The text of pane `i` (1-based) of the first panel.
fn pane(ed: &Editor, i: usize) -> String {
    let shown = ed.panels().next().expect("a panel");
    let view = shown.panes[i - 1].0;
    let doc = ed.view(view).unwrap().doc();
    ed.document(doc).unwrap().text().to_string()
}

fn header(ed: &Editor) -> String {
    ed.panels()
        .next()
        .map(|p| p.header.to_owned())
        .unwrap_or_default()
}

fn explorer_tree() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(home.join("d/sub")).unwrap();
    fs::write(home.join("d/f.rs"), "fn main() {}\n").unwrap();
    fs::write(home.join("d/g.txt"), "gee\n").unwrap();
    (dir, home)
}

#[test]
fn the_explorer_opens_at_the_buffers_directory_and_closes() {
    let (_d, home) = explorer_tree();
    let (mut ed, mut plugins) = explorer_session(&home, None);
    let file_view = ed.focus().unwrap();
    keys(&mut ed, &mut plugins, "space e");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    assert_eq!(pane(&ed, 2), "  sub/\n  f.rs\n  g.txt");
    assert!(header(&ed).starts_with("~/d"), "{}", header(&ed));
    assert!(
        header(&ed).ends_with("2/3"),
        "f.rs selected: {}",
        header(&ed)
    );
    assert!(pane(&ed, 1).contains("d/"), "{}", pane(&ed, 1));
    assert_eq!(pane(&ed, 3), "fn main() {}\n", "the preview");
    keys(&mut ed, &mut plugins, "j");
    assert!(header(&ed).ends_with("3/3"));
    assert_eq!(pane(&ed, 3), "gee\n");
    // Inside, `space` marks; `q` (or `esc`) closes.
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
    assert_eq!(ed.focus(), Some(file_view), "focus back on f.rs");
    // `space e` again opens it; outside the explorer it toggles.
    keys(&mut ed, &mut plugins, "space e");
    assert_eq!(ed.panels().count(), 1);
}

#[test]
fn the_explorer_creates_renames_copies_pastes_trashes_and_deletes() {
    let (_d, home) = explorer_tree();
    let d = home.join("d");
    let (mut ed, mut plugins) = explorer_session(&home, None);
    keys(&mut ed, &mut plugins, "space e");
    // Create a file, then directories with parents.
    keys(&mut ed, &mut plugins, "a n e w . t x t ret");
    assert!(d.join("new.txt").is_file(), "{}", ed.message());
    keys(&mut ed, &mut plugins, "a n / s / ret");
    assert!(d.join("n/s").is_dir(), "{}", ed.message());
    // Rename the selected (n/) to m.
    assert!(pane(&ed, 2).contains("n/"));
    keys(&mut ed, &mut plugins, "r backspace m ret");
    assert!(
        d.join("m/s").is_dir(),
        "{} | {}",
        ed.message(),
        pane(&ed, 2)
    );
    // Mark f.rs and g.txt, yank, enter sub, paste: copies.
    let go_to = |ed: &mut Editor, plugins: &mut Plugins, name: &str| {
        let rows = pane(ed, 2);
        let at = rows
            .lines()
            .position(|l| l.trim_start_matches(['*', ' ']).trim_end_matches('/') == name)
            .unwrap_or_else(|| panic!("{name} in {rows:?}"));
        keys(ed, plugins, "g g");
        for _ in 0..at {
            keys(ed, plugins, "j");
        }
    };
    go_to(&mut ed, &mut plugins, "f.rs");
    keys(&mut ed, &mut plugins, "space");
    go_to(&mut ed, &mut plugins, "g.txt");
    keys(&mut ed, &mut plugins, "space");
    assert!(pane(&ed, 2).contains("* f.rs") && pane(&ed, 2).contains("* g.txt"));
    keys(&mut ed, &mut plugins, "y");
    assert!(ed.message().contains("2 items yanked"), "{}", ed.message());
    go_to(&mut ed, &mut plugins, "sub");
    keys(&mut ed, &mut plugins, "l");
    assert!(header(&ed).starts_with("~/d/sub"), "{}", header(&ed));
    keys(&mut ed, &mut plugins, "p");
    assert!(
        d.join("sub/f.rs").is_file() && d.join("sub/g.txt").is_file(),
        "{}",
        ed.message()
    );
    assert!(d.join("f.rs").is_file(), "a copy leaves the original");
    // Back up, cut new.txt, paste into sub: a move.
    keys(&mut ed, &mut plugins, "h");
    go_to(&mut ed, &mut plugins, "new.txt");
    keys(&mut ed, &mut plugins, "x");
    go_to(&mut ed, &mut plugins, "sub");
    keys(&mut ed, &mut plugins, "l p");
    assert!(
        d.join("sub/new.txt").is_file() && !d.join("new.txt").exists(),
        "{}",
        ed.message()
    );
    // Trash g.txt (asks first: n keeps it, y trashes it).
    go_to(&mut ed, &mut plugins, "g.txt");
    keys(&mut ed, &mut plugins, "d n");
    assert!(d.join("sub/g.txt").exists(), "no keeps it");
    keys(&mut ed, &mut plugins, "d y");
    assert!(!d.join("sub/g.txt").exists(), "{}", ed.message());
    assert!(home.join(".trash/files/g.txt").is_file(), "in the trash");
    // Delete f.rs permanently.
    go_to(&mut ed, &mut plugins, "f.rs");
    keys(&mut ed, &mut plugins, "D y");
    assert!(!d.join("sub/f.rs").exists(), "{}", ed.message());
    assert!(!home.join(".trash/files/f.rs").exists(), "not trashed");
}

#[test]
fn the_explorer_opens_files_into_buffers() {
    let (_d, home) = explorer_tree();
    let (mut ed, mut plugins) = explorer_session(&home, None);
    keys(&mut ed, &mut plugins, "space e j");
    let opened = keys(&mut ed, &mut plugins, "l");
    assert_eq!(opened, [home.join("d/g.txt")], "{}", ed.message());
    assert_eq!(ed.panels().count(), 0, "it closed");
    let opened = keys(&mut ed, &mut plugins, "space e C-v");
    assert_eq!(opened, [home.join("d/f.rs")]);
}

/// Review Focus 2: the directory is deleted under the explorer.
#[test]
fn the_directory_vanishing_under_the_explorer_is_survived() {
    let (_d, home) = explorer_tree();
    let (mut ed, mut plugins) = explorer_session(&home, None);
    keys(&mut ed, &mut plugins, "space e");
    fs::remove_dir_all(home.join("d")).unwrap();
    keys(&mut ed, &mut plugins, "R");
    assert!(
        ed.message().contains(&home.join("d").display().to_string()),
        "{}",
        ed.message()
    );
    assert!(pane(&ed, 2).contains("cannot read"), "{}", pane(&ed, 2));
    keys(&mut ed, &mut plugins, "h");
    assert_eq!(header(&ed).split("  ").next(), Some("~"), "{}", header(&ed));
    // Acting on nothing does nothing.
    keys(&mut ed, &mut plugins, "l d");
    assert!(ed.prompt().is_none());
}

#[test]
fn a_revoked_default_grant_refuses() {
    let (_d, home) = explorer_tree();
    let (mut ed, mut plugins) = explorer_session(&home, Some("[plugins.explorer]\nallow = []\n"));
    keys(&mut ed, &mut plugins, "space e");
    assert!(ed.message().contains("may not read"), "{}", ed.message());
    assert!(
        ed.message().contains("add \"fs.read:")
            && ed.message().contains("[plugins.explorer] allow"),
        "{}",
        ed.message()
    );
}

#[test]
fn plugin_panel_lists_plugins_the_heap_and_reloads() {
    let (_d, home) = explorer_tree();
    let (mut ed, mut plugins) = explorer_session(&home, None);
    ed.run_named("plugin-panel", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    let head = header(&ed);
    assert!(head.starts_with("heap ") && head.contains(" KiB"), "{head}");
    let rows = pane(&ed, 1);
    assert!(rows.contains("explorer") && rows.contains("lazy"), "{rows}");
    assert!(rows.contains("fs.read:~ (default)"), "{rows}");
    assert!(
        rows.contains("plugin-panel") && rows.contains("plugins (default)"),
        "{rows}"
    );
    // `r` on its own row reloads it (its default `plugins` grant).
    let at = rows
        .lines()
        .position(|l| l.starts_with("plugin-panel"))
        .unwrap();
    keys(&mut ed, &mut plugins, "g g");
    for _ in 0..at {
        keys(&mut ed, &mut plugins, "j");
    }
    keys(&mut ed, &mut plugins, "r");
    assert_eq!(ed.message(), "reloaded plugin-panel");
}

// ---- Stage 13b T1: ed:run{cmd} ----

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

// ---- Stage 13b T3: git on space g ----

fn git_in(dir: &Path, args: &[&str]) -> String {
    let out = std::process::Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// A repository with `a.txt` committed, then changed, and `b.txt` new;
/// an editor started in it.
fn git_session(config: Option<&str>) -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let repo = fs::canonicalize(dir.path()).unwrap();
    git_in(&repo, &["init", "-q", "-b", "main"]);
    git_in(&repo, &["config", "user.name", "Test"]);
    git_in(&repo, &["config", "user.email", "test@example.invalid"]);
    git_in(&repo, &["config", "commit.gpgsign", "false"]);
    fs::write(repo.join("a.txt"), "one\n").unwrap();
    git_in(&repo, &["add", "a.txt"]);
    git_in(&repo, &["commit", "-q", "-m", "first"]);
    fs::write(repo.join("a.txt"), "one\nchanged\n").unwrap();
    fs::write(repo.join("b.txt"), "bee\n").unwrap();
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", config);
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("x"), Some(repo.join("a.txt")));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: repo.clone(),
        start: repo.clone(),
        trash: repo.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    (dir, repo, ed, plugins)
}

#[test]
fn git_shows_the_status_stages_commits_and_branches() {
    let (_d, repo, mut ed, mut plugins) = git_session(None);
    keys(&mut ed, &mut plugins, "space g");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    assert_eq!(
        pane(&ed, 1),
        "Unstaged (1)\n  M a.txt\nUntracked (1)\n  ?? b.txt",
        "{}",
        ed.message()
    );
    assert!(header(&ed).starts_with("main"), "{}", header(&ed));
    keys(&mut ed, &mut plugins, "j");
    assert!(
        pane(&ed, 2).contains("+changed"),
        "the diff: {}",
        pane(&ed, 2)
    );
    // Stage a.txt.
    keys(&mut ed, &mut plugins, "s");
    assert!(
        pane(&ed, 1).starts_with("Staged (1)\n  M a.txt"),
        "{}",
        pane(&ed, 1)
    );
    assert_eq!(
        git_in(&repo, &["diff", "--cached", "--name-only"]),
        "a.txt\n"
    );
    // Unstage it, stage it again.
    keys(&mut ed, &mut plugins, "g g j u");
    assert!(pane(&ed, 1).starts_with("Unstaged (1)"), "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "g g j s");
    // Commit with a message written in its dock.
    keys(&mut ed, &mut plugins, "c");
    assert_eq!(ed.panels().count(), 1, "the dock alone");
    keys(&mut ed, &mut plugins, "i s e c o n d esc C-c C-c");
    assert_eq!(
        git_in(&repo, &["log", "--format=%s", "-n", "1"]),
        "second\n",
        "{}",
        ed.message()
    );
    assert!(
        pane(&ed, 1).starts_with("Untracked (1)"),
        "{}",
        pane(&ed, 1)
    );
    // The log lists it.
    keys(&mut ed, &mut plugins, "l");
    assert!(
        pane(&ed, 1).contains("second") && pane(&ed, 1).contains("first"),
        "{}",
        pane(&ed, 1)
    );
    assert!(
        pane(&ed, 2).contains("a.txt"),
        "the commit's files: {}",
        pane(&ed, 2)
    );
    // A new branch from the branch list.
    keys(&mut ed, &mut plugins, "esc b");
    assert!(pane(&ed, 1).contains("* main"), "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "n f e a t ret");
    assert_eq!(
        git_in(&repo, &["branch", "--show-current"]),
        "feat\n",
        "{}",
        ed.message()
    );
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
}

#[test]
fn git_discards_only_after_asking() {
    let (_d, repo, mut ed, mut plugins) = git_session(None);
    keys(&mut ed, &mut plugins, "space g j X n");
    assert_eq!(
        fs::read_to_string(repo.join("a.txt")).unwrap(),
        "one\nchanged\n"
    );
    keys(&mut ed, &mut plugins, "X y");
    assert_eq!(
        fs::read_to_string(repo.join("a.txt")).unwrap(),
        "one\n",
        "{}",
        ed.message()
    );
}

#[test]
fn git_without_its_run_grant_says_so() {
    let (_d, _repo, mut ed, mut plugins) = git_session(Some("[plugins.git]\nallow = []\n"));
    keys(&mut ed, &mut plugins, "space g");
    assert!(
        ed.message().contains("may not run git") && ed.message().contains("run:git"),
        "{}",
        ed.message()
    );
}

// ---- Stage 13c-1 T3: git signs ----

/// A repository at `dir` (made if `repo`) with `a.txt` committed as
/// `committed`; an editor started there with `a.txt` open holding
/// `buffer`, and git loaded (its panel opened and closed).
fn signs_session(
    repo: bool,
    committed: &str,
    buffer: &str,
) -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::write(root.join("a.txt"), committed).unwrap();
    if repo {
        git_in(&root, &["init", "-q", "-b", "main"]);
        git_in(&root, &["config", "user.name", "Test"]);
        git_in(&root, &["config", "user.email", "test@example.invalid"]);
        git_in(&root, &["config", "commit.gpgsign", "false"]);
        git_in(&root, &["add", "a.txt"]);
        git_in(&root, &["commit", "-q", "-m", "first"]);
    }
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from(buffer), Some(root.join("a.txt")));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space g q");
    assert_eq!(ed.panels().count(), 0);
    (dir, root, ed, plugins)
}

/// The signs in the focused view's document: (line, sign), by line.
fn signs(ed: &Editor) -> Vec<(usize, char)> {
    let doc = ed.view_document(ed.focus().unwrap()).unwrap().1;
    let mut list: Vec<(usize, char)> = doc
        .markers()
        .iter()
        .filter_map(|m| {
            let sign = doc.markers().decor(m.id)?.sign?;
            Some((doc.text().line_of_offset(m.start).unwrap(), sign.ch))
        })
        .collect();
    list.sort_unstable();
    list
}

/// Past the signs' pause after an edit.
fn after_the_pause(ed: &mut Editor, plugins: &mut Plugins) {
    let later = ed
        .now()
        .saturating_add(std::time::Duration::from_millis(400));
    ed.tick_at(later);
    pump(ed, plugins);
}

#[test]
fn git_signs_mark_added_changed_and_removed_lines_and_follow_edits() {
    let (_d, _root, mut ed, mut plugins) =
        signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n5\nnew\n");
    // TWO changed; 4 removed below 3; new added.
    assert_eq!(
        signs(&ed),
        [(1, '~'), (2, '_'), (4, '+')],
        "{}",
        ed.message()
    );
    // A line opened above: the signs move with their lines at once, and
    // are worked out again after the pause.
    keys(&mut ed, &mut plugins, "g g i N esc");
    assert_eq!(signs(&ed), [(1, '~'), (2, '_'), (4, '+')]);
    after_the_pause(&mut ed, &mut plugins);
    assert_eq!(signs(&ed), [(0, '~'), (1, '~'), (2, '_'), (4, '+')]);
}

#[test]
fn git_signs_see_the_index_after_staging() {
    let (_d, root, mut ed, mut plugins) = signs_session(true, "1\n2\n", "1\n2\n");
    assert_eq!(signs(&ed), []);
    // Saved and staged from the panel: the signs are against the index.
    keys(&mut ed, &mut plugins, "g g i X esc");
    after_the_pause(&mut ed, &mut plugins);
    assert_eq!(signs(&ed), [(0, '~')]);
    fs::write(root.join("a.txt"), "X1\n2\n").unwrap();
    keys(&mut ed, &mut plugins, "space g j s q");
    assert_eq!(
        git_in(&root, &["diff", "--cached", "--name-only"]),
        "a.txt\n",
        "{}",
        ed.message()
    );
    assert_eq!(signs(&ed), [], "{}", ed.message());
}

#[test]
fn git_signs_outside_a_repository_are_none_and_say_nothing() {
    let (_d, _root, mut ed, mut plugins) = signs_session(false, "1\n", "1\nnew\n");
    assert_eq!(signs(&ed), []);
    keys(&mut ed, &mut plugins, "g g i N esc");
    after_the_pause(&mut ed, &mut plugins);
    assert_eq!(signs(&ed), []);
    assert_eq!(ed.message(), "", "no error from the signs");
}

/// `model.luau`'s diff, hunks and signs, in a plugin that requires it.
#[test]
fn git_model_diffs_lines_and_reads_hunk_headers() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("m");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"m\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("model.luau"),
        include_str!("../../../plugins/git/model.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local model = require("./model")
        local function show(hunks)
            if hunks == nil then
                return "nil"
            end
            local out = {}
            for _, h in ipairs(hunks) do
                out[#out + 1] = table.concat(h, ",")
            end
            return table.concat(out, " ")
        end
        local function signs(hunks)
            local out = {}
            for _, s in ipairs(model.signs(hunks)) do
                out[#out + 1] = s.line .. s.sign
            end
            return table.concat(out, " ")
        end
        local function lines(s)
            return string.split(s, "\n")
        end
        ed:command("go", "", function(ed)
            local r = {
                show(model.diff(lines("a\nb\nc"), lines("a\nb\nc"), 10)),
                show(model.diff(lines("a\nb\nc\nd\ne"), lines("a\nB\nc\ne\nf"), 10)),
                show(model.diff(lines("a\nb"), lines("x\na\nb"), 10)),
                show(model.diff(lines("a\nb"), lines("b"), 10)),
                show(model.diff(lines("a\nb\nc\nd"), lines("A\nb\nC\nd"), 1)),
                signs(model.diff(lines("a\nb"), lines("b"), 10)),
                signs(model.diff(lines("a\nb\nc\nd\ne"), lines("a\nB\nc\ne\nf"), 10)),
                show(model.hunks("@@ -2 +2 @@ a\n-b\n+B\n@@ -4 +3,0 @@\n-d\n@@ -5,0 +5,2 @@ e\n+f\n+g\n@@ -1 +0,0 @@\n-x\n")),
            }
            ed:notify(table.concat(r, "|"))
        end)"#,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        ed.message(),
        [
            // Equal: none.
            "",
            // b changed; d removed after c; f added at the end.
            "1,1,1,1 3,1,3,0 5,0,4,1",
            // An added first line.
            "0,0,0,1",
            // A removed first line.
            "0,1,0,0",
            // Past the limit.
            "nil",
            // Its sign on the first line.
            "0_",
            "1~ 2_ 4+",
            // git's headers as hunks: changed, removed, added, removed at
            // the top.
            "1,1,1,1 3,1,3,0 5,0,4,2 0,1,0,0",
        ]
        .join("|")
    );
}

// ---- Stage 13c-2 D5: ed:pick ----

#[test]
fn a_task_picks_an_item_and_gets_its_own_table_back() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("p");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"p\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local item = ed:pick({ title = "Fruit", items = {
                    { text = "apple", value = 1 },
                    { text = "cherry", detail = "red", value = 3, preview = "a\nstone" },
                } })
                ed:notify(item and (item.text .. " " .. item.value) or "none")
            end)
        end)
        ed:command("outside", "", function(ed)
            local ok, e = pcall(ed.pick, ed, { items = {} })
            ed:notify(tostring(e):match("only in a task") or tostring(e))
        end)"#,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.picker_title(), "Fruit");
    keys(&mut ed, &mut plugins, "c h e");
    assert_eq!(
        ed.picker_preview_text().map(|t| t.to_string()).as_deref(),
        Some("a\nstone")
    );
    keys(&mut ed, &mut plugins, "ret");
    assert_eq!(ed.message(), "cherry 3");
    // Escape answers nil.
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    keys(&mut ed, &mut plugins, "esc");
    assert_eq!(ed.message(), "none");
    ed.run_named("outside", &Context::default());
    assert_eq!(ed.message(), "only in a task");
}

// ---- Stage 13c-2 D6: which-key ----

#[test]
fn which_key_loads_on_the_first_pending_sequence_and_follows_it() {
    let mut ed = Editor::new(200, 30);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let doc = ed.open(Text::from("abc\n"), None);
    let view = ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    assert!(
        plugins
            .host()
            .is_none_or(|h| h.owner("which-key").is_none()),
        "lazy"
    );
    keys(&mut ed, &mut plugins, "space");
    assert_eq!(ed.panels().count(), 0, "not before the wait");
    let later = ed
        .now()
        .saturating_add(std::time::Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    let shown = pane(&ed, 1);
    assert!(
        shown.contains("f    picker-files") && shown.contains("l    +prefix"),
        "{shown}"
    );
    assert_eq!(ed.focus(), Some(view), "the focus stays");
    // The next key goes on with the sequence; the dock follows it.
    keys(&mut ed, &mut plugins, "w");
    assert_eq!(ed.pending_keys().map(|p| p.keys.len()), Some(2));
    assert!(pane(&ed, 1).contains("vsplit"), "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "esc");
    assert_eq!(ed.panels().count(), 0);
    assert_eq!(ed.focus(), Some(view));
}

// ---- Stage 13c-2: the todo plugin ----

#[test]
fn todo_marks_the_words_on_screen_and_picks_one() {
    let mut ed = Editor::new(80, 20);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let text = "a\n// TODO: tidy\nb NOTE c\nTODOS are not\nx FIXME\n";
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space T");
    assert_eq!(ed.picker_title(), "TODO", "{}", ed.message());
    let p = ed.picker().unwrap();
    let rows: Vec<String> = (0..p.rows().len())
        .map(|i| p.item(i).unwrap().label.clone())
        .collect();
    assert_eq!(rows, ["TODO: tidy", "NOTE c", "FIXME"]);
    // The words on screen are marked, each in its scope.
    let d = ed.document(doc).unwrap();
    let mut marks: Vec<(String, String)> = d
        .markers()
        .iter()
        .map(|m| {
            (
                text[m.start..m.end].to_owned(),
                ed.scope_name(m.decoration.unwrap()).unwrap().to_owned(),
            )
        })
        .collect();
    marks.sort();
    assert_eq!(
        marks,
        [
            ("FIXME".to_owned(), "ui.todo.fixme".to_owned()),
            ("NOTE".to_owned(), "ui.todo.note".to_owned()),
            ("TODO:".to_owned(), "ui.todo".to_owned()),
        ]
    );
    // Picking one goes to its word.
    keys(&mut ed, &mut plugins, "N O ret");
    assert!(ed.picker().is_none());
    assert_eq!(ed.cursor_position(view), Some(text.find("NOTE").unwrap()));
    // A word typed later is marked once the edit is drawn.
    keys(&mut ed, &mut plugins, "g g i T O D O space esc");
    let d = ed.document(doc).unwrap();
    let now = d.text().to_string();
    let todos = d
        .markers()
        .iter()
        .filter(|m| m.decoration.and_then(|s| ed.scope_name(s)) == Some("ui.todo"))
        .map(|m| now[m.start..m.end].to_owned())
        .collect::<Vec<_>>();
    assert_eq!(todos.len(), 2, "{now:?} {todos:?}");
}

// ---- Stage 13c-3 D8: the syntax node, end to end ----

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

// ---- Stage 14a: a plugin's own data directory ----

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

// ---- Stage 14: the agent harness, with a fake Claude Code ----

/// A fake `claude -p --input-format stream-json ...`: for each prompt it
/// streams a reply, "edits" `file` (writes "two"), reports a failed Bash
/// call and ends the turn; a prompt saying "slow" waits 10 s before its
/// end (to be stopped). Its arguments go to `args.txt`.
fn fake_claude(dir: &Path, file: &Path) -> PathBuf {
    let script = dir.join("fake-claude");
    let f = file.display();
    fs::write(
        &script,
        format!(
            r#"#!/bin/sh
echo "$@" >> "{dir}/args.txt"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{dir}/stdin.txt"
  echo '{{"type":"system","subtype":"init","session_id":"s-1","model":"fake-model"}}'
  echo '{{"type":"stream_event","event":{{"type":"message_start","message":{{"id":"m1"}}}}}}'
  echo '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"I will "}}}}}}'
  echo '{{"type":"stream_event","event":{{"type":"content_block_delta","delta":{{"type":"text_delta","text":"edit it."}}}}}}'
  echo '{{"type":"assistant","message":{{"id":"m1","content":[{{"type":"text","text":"I will edit it."}}]}}}}'
  printf 'two\n' > "{f}"
  echo '{{"type":"assistant","message":{{"id":"m2","content":[{{"type":"tool_use","id":"t1","name":"Edit","input":{{"file_path":"{f}","old_string":"one","new_string":"two"}}}}]}}}}'
  echo '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t1","content":"ok"}}]}}}}'
  echo '{{"type":"assistant","message":{{"id":"m3","content":[{{"type":"tool_use","id":"t2","name":"Bash","input":{{"command":"false"}}}}]}}}}'
  echo '{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t2","content":"exit 1","is_error":true}}]}}}}'
  echo '{{"type":"assistant","message":{{"id":"m4","content":[{{"type":"text","text":"Done."}}]}}}}'
  case "$line" in *slow*) sleep 10 ;; esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"Done.","total_cost_usd":0.0123,"num_turns":3,"session_id":"s-1"}}'
done
"#,
            dir = dir.display()
        ),
    )
    .unwrap();
    std::process::Command::new("chmod")
        .args(["+x", &script.display().to_string()])
        .status()
        .unwrap();
    script
}

/// Job events as the test runner forwards them.
type JobEvents = std::sync::mpsc::Receiver<(Owner, u64, flash_core::procjob::JobEvent)>;

/// An editor with `a.txt` ("one\n") open and the bundled plugins, the
/// agent granted `run:<fake>`, a real job runner; and its job events.
fn agent_session() -> (
    tempfile::TempDir,
    PathBuf,
    PathBuf,
    Editor,
    Plugins,
    JobEvents,
) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let file = t.join("a.txt");
    fs::write(&file, "one\n").unwrap();
    let fake = fake_claude(&t, &file);
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{}\"]\n",
            fake.display(),
            t.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    ed.opened(file.clone(), flash_core::file::load(&file));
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
    plugins.load_init(&mut ed, None);
    (dir, t, fake, ed, plugins, rx)
}

#[test]
fn asking_about_a_selection_sends_exactly_its_text_and_lines() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let b = t.join("b.txt");
    fs::write(&b, "l1\nl2\nl3\n").unwrap();
    ed.opened(b.clone(), flash_core::file::load(&b));
    let v = ed.focus().unwrap();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.set_focus(v).unwrap();
    // Line 2 selected whole: [3, 6) is "l2\n" (ranges are half-open).
    ed.set_selection(
        v,
        flash_core::Selection::single(flash_core::Range::new(3, 6)),
    )
    .unwrap();
    ed.run_named("agent-ask-selection", &Context::default());
    pump(&mut ed, &mut plugins);
    keys(&mut ed, &mut plugins, "w h y ret");
    until(&mut ed, &mut plugins, &rx, |_| {
        fs::read_to_string(t.join("stdin.txt")).is_ok_and(|s| s.contains("why"))
    });
    let stdin = fs::read_to_string(t.join("stdin.txt")).unwrap();
    // The fake keeps each line as sent (`printf '%s'`, which no shell's
    // `echo` does for `\n`), so line breaks are JSON's `\n`.
    let want = format!("In `{}`, lines 2-2:\n```\nl2\n```\nwhy", b.display());
    assert!(stdin.contains(&want.replace('\n', "\\n")), "{stdin}");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("3 turns")
    });
    // A selection ending in a multibyte character: "café" on line 3.
    ed.set_focus(v).unwrap();
    ed.set_selection(v, flash_core::Selection::point(6))
        .unwrap();
    keys(&mut ed, &mut plugins, "i c a f é esc");
    let text = focused_text(&ed);
    let at = text.find("café").unwrap();
    ed.set_selection(
        v,
        flash_core::Selection::single(flash_core::Range::new(at, at + "café".len())),
    )
    .unwrap();
    ed.run_named("agent-ask-selection", &Context::default());
    pump(&mut ed, &mut plugins);
    keys(&mut ed, &mut plugins, "w h a t ret");
    until(&mut ed, &mut plugins, &rx, |_| {
        fs::read_to_string(t.join("stdin.txt")).is_ok_and(|s| s.contains("what"))
    });
    let stdin = fs::read_to_string(t.join("stdin.txt")).unwrap();
    let want = format!("In `{}`, lines 3-3:\n```\ncafé\n```\nwhat", b.display());
    assert!(
        stdin.contains(&want.replace('\n', "\\n")),
        "{stdin}\n{}",
        ed.message()
    );
}

#[test]
fn what_the_agent_wrote_while_its_dock_was_closed_is_styled_when_it_opens() {
    let (_d, _t, fake, mut ed, mut plugins, rx) = agent_session();
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    // Closed before any output; the turn goes on to its end (the reload).
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.panels().count(), 0);
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    let styled = styled(&ed);
    for want in [
        ("  ▸ Edit a.txt\n", "ui.virtual-text"),
        ("    ✗ exit 1\n", "ui.sign.error"),
        ("  — 3 turns · $0.0123\n\n", "ui.panel.footer"),
    ] {
        assert!(
            styled.contains(&(want.0.to_owned(), want.1.to_owned())),
            "{want:?} in {styled:?}"
        );
    }
}

#[test]
fn the_agent_streams_a_turn_notes_its_edits_and_reloads_the_file() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    // Its dock opens (loading it), then the program is pointed at the fake.
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.panels()
            .next()
            .is_some_and(|_| pane(ed, 1).contains("turns"))
    });
    let log = pane(&ed, 1);
    assert!(log.contains("▶ You") && log.contains("fix it\n"), "{log}");
    assert_eq!(
        log.matches("I will edit it.").count(),
        1,
        "streamed once: {log}"
    );
    assert!(log.contains("  ▸ Edit a.txt\n"), "{log}");
    assert!(log.contains("  ▸ Bash false\n    ✗ exit 1\n"), "{log}");
    assert!(log.contains("Done.\n  — 3 turns · $0.0123\n"), "{log}");
    // The prompt as Claude Code reads it.
    let stdin = fs::read_to_string(t.join("stdin.txt")).unwrap();
    assert_eq!(
        stdin.lines().next().map(|l| format!("{l}\n")).unwrap(),
        "{\"message\":{\"content\":\"fix it\",\"role\":\"user\"},\"type\":\"user\"}\n"
    );
    let args = fs::read_to_string(t.join("args.txt")).unwrap();
    assert!(
        args.starts_with("-p --input-format stream-json --output-format stream-json --verbose")
            && args.contains("--permission-mode acceptEdits"),
        "{args}"
    );
    // The open buffer took the file's new text.
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    // Stopped mid-turn, the next prompt starts it again on the session.
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("slow"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("Done.").count() == 2
    });
    ed.run_named("agent-stop", &Context::default());
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— stopped")
    });
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("again"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("turns").count() == 2
    });
    assert!(
        !pane(&ed, 1).contains("the agent stopped"),
        "{}",
        pane(&ed, 1)
    );
    let args = fs::read_to_string(t.join("args.txt")).unwrap();
    assert!(
        args.lines().nth(1).unwrap().ends_with("--resume s-1"),
        "{args}"
    );
}

#[test]
fn the_agent_without_its_grant_says_what_to_allow() {
    let (_d, _t, fake, mut ed, mut plugins, rx) = agent_session();
    ed.load_config(
        "config.toml",
        Some("[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = []\n"),
    );
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("hi"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("  ! ")
    });
    let log = pane(&ed, 1);
    assert!(
        log.contains("may not run") && log.contains("[plugins.agent] allow"),
        "{log}"
    );
}

/// The agent's protocol module: line splitting, and Claude Code's and pi's
/// events normalized.
#[test]
fn the_agent_protocols_decode_to_one_event_shape() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("m");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"m\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("protocol.luau"),
        include_str!("../../../plugins/agent/protocol.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local proto = require("./protocol")
        local function show(events)
            local out = {}
            for _, e in ipairs(events) do
                local bits = { e.kind }
                for _, k in ipairs({ "text", "name", "path", "id", "cost", "turns", "error", "session" }) do
                    if e[k] ~= nil then
                        bits[#bits + 1] = k .. "=" .. tostring(e[k])
                    end
                end
                out[#out + 1] = table.concat(bits, ",")
            end
            return table.concat(out, ";")
        end
        ed:command("go", "", function(ed)
            local r = {}
            -- Lines split across chunks, CRLF, blank lines.
            local split = proto.lines()
            local a = split('{"a":1}\n{"b"')
            local b = split(':2}\r\n\n')
            r[#r + 1] = #a .. #b .. a[1] .. b[1]
            -- pi: deltas, an edit's path, its result, the cost, the end.
            local pi = proto.pi.decoder()
            local ev = {}
            for _, line in ipairs({
                '{"type":"response","command":"prompt","success":true,"data":{"disposition":"started"}}',
                '{"type":"message_update","usage":{"cost":{"total":0.002}},"assistantMessageEvent":{"type":"text_delta","contentIndex":0,"delta":"Hi"}}',
                '{"type":"message_end","message":{"role":"assistant"}}',
                '{"type":"tool_execution_start","toolCallId":"c1","toolName":"edit","args":{"path":"src/a.rs","oldText":"x"}}',
                '{"type":"tool_execution_end","toolCallId":"c1","toolName":"edit","result":{"content":[{"type":"text","text":"bad"}]},"isError":true}',
                '{"type":"agent_end","messages":[]}',
                '{"type":"agent_settled","aborted":false}',
                '{"type":"response","command":"set_model","success":false,"error":"no such model"}',
                'not json',
            }) do
                for _, e in ipairs(pi(line)) do
                    ev[#ev + 1] = e
                end
            end
            r[#r + 1] = show(ev)
            -- Claude: a tool result given as blocks; an error result.
            local c = proto.claude.decoder()
            ev = {}
            for _, line in ipairs({
                '{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t9","content":[{"type":"text","text":"a"},{"type":"text","text":"b"}],"is_error":false}]}}',
                '{"type":"assistant","message":{"id":"m","content":[{"type":"tool_use","id":"t8","name":"Write","input":{"file_path":"/x/y.md","content":"z"}}]}}',
                '{"type":"result","subtype":"error_max_turns","is_error":true,"num_turns":9}',
            }) do
                for _, e in ipairs(c(line)) do
                    ev[#ev + 1] = e
                end
            end
            r[#r + 1] = show(ev)
            r[#r + 1] = proto.summary({ name = "Bash", input = { command = "ls  -la\n/tmp" } })
            r[#r + 1] = table.concat(proto.claude.command({ program = "c", model = "m", allowed_tools = { "Read" } }), " ")
            r[#r + 1] = table.concat(proto.pi.command({}), " ")
            ed:notify(table.concat(r, "|"))
        end)"#,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    assert_eq!(
        ed.message(),
        [
            "11{\"a\":1}{\"b\":2}",
            "text,text=Hi;tool,name=edit,path=src/a.rs,id=c1;tool_result,text=bad,id=c1,error=true;\
             done,cost=0.002;error,text=no such model",
            "tool_result,text=a\nb,id=t9,error=false;tool,name=Write,path=/x/y.md,id=t8;\
             done,turns=9,error=error_max_turns",
            "Bash ls -la /tmp",
            "c -p --input-format stream-json --output-format stream-json --verbose \
             --include-partial-messages --model m --allowedTools Read",
            "pi --mode rpc --no-session",
        ]
        .join("|")
    );
}

/// Another plugin is an agent backend: it provides `agent.backend.echo`
/// and emits `echo:agent-event`s, and the agent's dock shows its turn.
#[test]
fn a_plugin_can_be_the_agents_backend() {
    let (_d, t, _fake, mut ed, mut plugins, rx) = agent_session();
    let echo = t.join("echo.luau");
    fs::write(
        &echo,
        r#"local ed = ...
        ed:provide("agent.backend.echo", {
            start = function(ed, opts) STARTED = true end,
            send = function(ed, text)
                ed:emit("agent-event", { kind = "text", text = "echo: " .. text })
                ed:emit("agent-event", { kind = "tool", name = "Write", path = "/tmp/x", input = {} })
                ed:emit("agent-event", { kind = "done", turns = 1 })
            end,
            stop = function(ed) end,
        })"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: echo });
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "echo")
        .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("hello"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— 1 turn")
    });
    let log = pane(&ed, 1);
    assert!(
        log.contains("◆ echo\necho: hello\n  ▸ Write /tmp/x\n  — 1 turn\n"),
        "{log}"
    );
}

/// A session belongs to its backend: Claude Code does not resume another
/// backend's.
#[test]
fn claude_code_resumes_only_its_own_session() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let other = t.join("other.luau");
    fs::write(
        &other,
        r#"local ed = ...
        ed:provide("agent.backend.other", {
            start = function(ed, opts) end,
            send = function(ed, text)
                ed:emit("agent-event", { kind = "init", session = "not-claudes" })
                ed:emit("agent-event", { kind = "done", turns = 1 })
            end,
            stop = function(ed) end,
        })"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: other });
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    let ask = |ed: &mut Editor, text: &str| {
        ed.run_named(
            "agent-ask",
            &Context {
                arg: Some(text),
                ..Context::default()
            },
        );
    };
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "other")
        .unwrap();
    ask(&mut ed, "hi");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— 1 turn")
    });
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "claude")
        .unwrap();
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ask(&mut ed, "hello");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("3 turns")
    });
    let args = fs::read_to_string(t.join("args.txt")).unwrap();
    assert!(!args.contains("--resume"), "{args}");
    // A turn on the other backend, then Claude Code again: its own
    // session (s-1) is resumed.
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "other")
        .unwrap();
    ask(&mut ed, "aside");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("— 1 turn").count() == 2
    });
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "claude")
        .unwrap();
    ask(&mut ed, "back");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("3 turns").count() == 2
    });
    let args = fs::read_to_string(t.join("args.txt")).unwrap();
    assert!(
        args.lines()
            .nth(1)
            .is_some_and(|l| l.ends_with("--resume s-1")),
        "{args}"
    );
}

/// A turn that fails and exits, with a prompt queued: the queued prompt
/// starts a new process, and the old one's exit, in the same batch, is
/// not taken for the new one's.
#[test]
fn an_exit_after_the_next_prompt_started_a_process_is_ignored() {
    queued_prompt_after_a_failed_turn("");
}

/// The same, but the process ends after the queued prompt was written to
/// it (it was still running): the prompt it never read goes to a new one.
#[test]
fn a_prompt_written_to_a_process_that_then_exits_is_sent_again() {
    queued_prompt_after_a_failed_turn("sleep 0.3; ");
}

fn queued_prompt_after_a_failed_turn(delay: &str) {
    let (_d, t, _fake, mut ed, mut plugins, rx) = agent_session();
    let fake = t.join("fake-claude");
    fs::write(
        &fake,
        format!(
            r#"#!/bin/sh
echo "$@" >> "{dir}/args.txt"
while IFS= read -r line; do
  printf '%s\n' "$line" >> "{dir}/stdin.txt"
  case "$line" in
    *first*) echo '{{"type":"result","subtype":"error_during_execution","is_error":true,"result":"boom"}}'; {delay}exit 1 ;;
  esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1}}'
done
"#,
            dir = t.display()
        ),
    )
    .unwrap();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    for text in ["first", "second"] {
        ed.run_named(
            "agent-ask",
            &Context {
                arg: Some(text),
                ..Context::default()
            },
        );
    }
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— 1 turn")
    });
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("third"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).matches("— 1 turn").count() == 2
    });
    let starts = fs::read_to_string(t.join("args.txt"))
        .unwrap()
        .lines()
        .count();
    assert_eq!(
        starts,
        2,
        "the third prompt went to the second process: {}",
        pane(&ed, 1)
    );
    assert!(
        !pane(&ed, 1).contains("the agent stopped (code 1)\n  — 1 turn"),
        "{}",
        pane(&ed, 1)
    );
}

/// A backend that ends a stopped turn itself (pi, a plugin): the next
/// prompt waits for that turn's `done`, so it is not taken for its own.
#[test]
fn a_stopped_backend_turn_ends_before_the_next_prompt_goes() {
    let (_d, t, _fake, mut ed, mut plugins, rx) = agent_session();
    let slow = t.join("slow.luau");
    fs::write(
        &slow,
        r#"local ed = ...
        local sent = {}
        local waits = true
        ed:provide("agent.backend.slow", {
            start = function(ed, opts) end,
            send = function(ed, text) sent[#sent + 1] = text end,
            -- true: it ends the turn itself, with a done.
            stop = function(ed) return waits end,
        })
        ed:command("slow-nowait", "", function(ed) waits = false end)
        ed:command("slow-sent", "", function(ed) ed:notify(table.concat(sent, ",")) end)
        ed:command("slow-finish", "", function(ed)
            ed:emit("agent-event", { kind = "done", error = "aborted" })
        end)"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: slow });
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "slow")
        .unwrap();
    let ask = |ed: &mut Editor, plugins: &mut Plugins, text: &str| {
        ed.run_named(
            "agent-ask",
            &Context {
                arg: Some(text),
                ..Context::default()
            },
        );
        pump(ed, plugins);
    };
    let sent = |ed: &mut Editor, plugins: &mut Plugins| {
        ed.run_named("slow-sent", &Context::default());
        pump(ed, plugins);
        ed.message().to_owned()
    };
    ask(&mut ed, &mut plugins, "a");
    ed.run_named("agent-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(pane(&ed, 1).contains("— stopping"), "{}", pane(&ed, 1));
    ask(&mut ed, &mut plugins, "b");
    assert_eq!(sent(&mut ed, &mut plugins), "a", "b waits for a's end");
    ed.run_named("slow-finish", &Context::default());
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("error: aborted")
    });
    pump(&mut ed, &mut plugins);
    assert_eq!(sent(&mut ed, &mut plugins), "a,b");
    // A stop with no answer: the first stop's timer (due at 10 s) does not
    // end the second's wait (due at 15 s); the wait's end sends what was
    // asked meanwhile.
    let t0 = ed.now();
    ed.tick_at(t0.saturating_add(Duration::from_secs(5)));
    pump(&mut ed, &mut plugins);
    ed.run_named("agent-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    ask(&mut ed, &mut plugins, "c");
    ed.tick_at(t0.saturating_add(Duration::from_millis(10_100)));
    pump(&mut ed, &mut plugins);
    assert!(!pane(&ed, 1).contains("no answer"), "{}", pane(&ed, 1));
    assert_eq!(sent(&mut ed, &mut plugins), "a,b");
    ed.tick_at(t0.saturating_add(Duration::from_millis(15_100)));
    pump(&mut ed, &mut plugins);
    assert!(
        pane(&ed, 1).contains("— stopped (no answer)"),
        "{}",
        pane(&ed, 1)
    );
    assert_eq!(sent(&mut ed, &mut plugins), "a,b,c");
    // The stopped turn's done, late: dropped, not taken for c's end.
    ed.run_named("slow-finish", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        pane(&ed, 1).matches("error: aborted").count(),
        1,
        "{}",
        pane(&ed, 1)
    );
    ask(&mut ed, &mut plugins, "c2");
    assert_eq!(sent(&mut ed, &mut plugins), "a,b,c", "c2 waits for c's end");
    // A backend whose stop returns nothing: the turn ends at once.
    ed.run_named("slow-nowait", &Context::default());
    ed.run_named("agent-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(pane(&ed, 1).ends_with("— stopped\n\n"), "{}", pane(&ed, 1));
    ask(&mut ed, &mut plugins, "d");
    assert_eq!(sent(&mut ed, &mut plugins), "a,b,c,d");
}

#[test]
fn agent_files_lists_the_agents_edit_signs_it_and_reverts_it() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let config = format!(
        "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{t}\"]\n\
         [plugins.agent-files]\nallow = [\"fs.read:{t}\", \"fs.write:{t}\", \"open:{t}\"]\n",
        fake.display(),
        t = t.display()
    );
    ed.load_config("config.toml", Some(&config));
    assert_eq!(ed.config_errors(), []);
    let file = t.join("a.txt");
    let view = ed.focus().unwrap();
    let doc = ed.view(view).unwrap().doc();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    // Its signs come a moment after the turn's end.
    let later = ed.now().saturating_add(Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    let d = ed.document(doc).unwrap();
    let signs: Vec<char> = d
        .markers()
        .iter()
        .filter_map(|m| Some(d.markers().decor(m.id)?.sign?.ch))
        .collect();
    assert_eq!(signs, ['▎'], "the changed line");
    // The panel: the file, its counts, its diff against the buffer's text.
    ed.set_focus(view).unwrap();
    keys(&mut ed, &mut plugins, "q space A");
    let list = ed
        .panels()
        .find(|p| p.panes.len() == 2)
        .map(|p| {
            let v = p.panes[0].0;
            ed.document(ed.view(v).unwrap().doc())
                .unwrap()
                .text()
                .to_string()
        })
        .unwrap_or_default();
    assert_eq!(list, "  1  a.txt  +1 -1", "{}", ed.message());
    let diff_text = ed
        .panels()
        .find(|p| p.panes.len() == 2)
        .map(|p| {
            let v = p.panes[1].0;
            ed.document(ed.view(v).unwrap().doc())
                .unwrap()
                .text()
                .to_string()
        })
        .unwrap();
    assert!(
        diff_text.ends_with("@@ -1,1 +1,1 @@\n-one\n+two"),
        "{diff_text}"
    );
    // Revert, after asking: the file and its buffer go back.
    keys(&mut ed, &mut plugins, "r y");
    assert_eq!(
        fs::read_to_string(&file).unwrap(),
        "one\n",
        "{}",
        ed.message()
    );
    assert_eq!(ed.document(doc).unwrap().text(), "one\n");
    // No longer the agent's: its sign is gone, and stays gone.
    let later = ed.now().saturating_add(Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    let d = ed.document(doc).unwrap();
    assert_eq!(d.markers().iter().count(), 0, "signs left after a revert");
}

#[test]
fn agent_files_revert_keeps_the_files_bom() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let config = format!(
        "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{t}\"]\n\
         [plugins.agent-files]\nallow = [\"fs.read:{t}\", \"fs.write:{t}\", \"open:{t}\"]\n",
        fake.display(),
        t = t.display()
    );
    ed.load_config("config.toml", Some(&config));
    let file = t.join("a.txt");
    // The file has a BOM, and the agent's edit keeps it.
    fs::write(&file, "\u{feff}one\n").unwrap();
    let script = fs::read_to_string(&fake).unwrap();
    fs::write(
        &fake,
        script.replace("printf 'two\\n'", "printf '\\357\\273\\277two\\n'"),
    )
    .unwrap();
    let view = ed.focus().unwrap();
    let doc = ed.view(view).unwrap().doc();
    ed.run_named("reload-force", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.document(doc).unwrap().text(), "one\n");
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    let later = ed.now().saturating_add(Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    ed.set_focus(view).unwrap();
    keys(&mut ed, &mut plugins, "q space A");
    keys(&mut ed, &mut plugins, "r y");
    assert_eq!(
        fs::read(&file).unwrap(),
        "\u{feff}one\n".as_bytes(),
        "{}",
        ed.message()
    );
}

#[test]
fn agent_files_reads_edits_other_agents_logged() {
    let (_d, t, _fake, mut ed, mut plugins, _rx) = agent_session();
    fs::write(t.join("b.txt"), "x\n").unwrap();
    let log = t.join("flash/plugins/agent-files");
    fs::create_dir_all(&log).unwrap();
    fs::write(
        log.join("edits.jsonl"),
        format!(
            "{{\"path\":\"{}\",\"tool\":\"Write\"}}\n{{\"path\":\"b.txt\",\"tool\":\"Edit\"}}\n{{\"path\":\"partial",
            t.join("a.txt").display()
        ),
    )
    .unwrap();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.agent-files]\nallow = [\"fs.read:{}\"]\n",
            t.display()
        )),
    );
    keys(&mut ed, &mut plugins, "space A");
    let later = ed.now().saturating_add(Duration::from_millis(1100));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    // Newest first; a.txt's buffer is its content before (unchanged here),
    // b.txt's is unknown (not open, no git): no counts. The partial line
    // waits.
    assert_eq!(
        pane(&ed, 1),
        "  1  b.txt\n  1  a.txt  +0 -0",
        "{}",
        ed.message()
    );
}

// ---- Stage 14: the notes plugin ----

/// mail's message module: padding, a draft without headers, and the
/// encoded words of names and long subjects.
#[test]
fn mail_message_pads_parses_and_encodes_headers() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("m");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"m\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("message.luau"),
        include_str!("../../../plugins/mail/message.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r###"local ed = ...
        local message = require("./message")
        ed:command("go", "", function(ed)
            local r = {}
            r[#r + 1] = message.pad("abcdefghij", 5) .. "|" .. message.pad("Zoë Ångström", 4) .. "|" .. message.pad("ab", 4) .. "|"
            local d = message.parse(message.SEPARATOR .. "\nTo: x@y\nhi\n")
            r[#r + 1] = tostring(d.headers.To) .. ":" .. d.body
            -- The separator joined to a header line (J): no separator.
            local none, why = message.parse("Subject: x" .. message.SEPARATOR .. "\nhi\n")
            -- The separator as the last line: an empty body.
            local last = message.parse("To: a@b\n" .. message.SEPARATOR)
            r[#r + 1] = tostring(none) .. "/" .. tostring(why) .. "/" .. last.headers.To .. "[" .. last.body .. "]"
            local long = string.rep("é", 40)
            local out = message.compose({
                headers = { From = "Me <me@x>", To = '"Müller, José" <j@x>, b@y', Subject = long },
                order = { "From", "To", "Subject" },
                body = "hi",
            }, nil, 0, "h")
            r[#r + 1] = out
            -- The subject's words: how many, the longest, and their text.
            local words, longest, text = 0, 0, ""
            local subject = string.match(out, "\r\nSubject: (.-)\r\n%S")
            for w in string.gmatch(subject, "=%?UTF%-8%?B%?([^?]*)%?=") do
                words += 1
                longest = math.max(longest, #w + 12)
                local piece = base64.decode(w)
                text ..= piece
                r[#r + 1] = tostring(utf8.len(piece) ~= nil)
            end
            r[#r + 1] = words .. " " .. longest .. " " .. tostring(text == long)
            ed:notify(table.concat(r, "¦"))
        end)"###,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    let got: Vec<String> = ed.message().split('¦').map(str::to_owned).collect();
    // n columns: n - 1 whole characters and the ellipsis.
    assert_eq!(got[0], "abcd…|Zoë…|ab  |", "{}", ed.message());
    // A draft that starts with the separator has no headers.
    assert_eq!(got[1], "nil:To: x@y\nhi\n");
    assert_eq!(got[2], "nil/no '--text follows this line--' line/a@b[]");
    let sent = &got[3];
    assert!(sent.starts_with("From: Me <me@x>\r\n"), "{sent}");
    assert!(
        sent.contains("\r\nTo: =?UTF-8?B?TcO8bGxlciwgSm9zw6k=?= <j@x>, b@y\r\n"),
        "{sent}"
    );
    // 80 bytes of é: two words of whole characters, each within 75.
    assert_eq!(got[4..], ["true", "true", "2 72 true"], "{sent}");
}

/// notes' markdown module: inline pieces, blocks, links, tags, rendering.
#[test]
fn notes_markdown_reads_obsidian_syntax() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = dir.path().join("m");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"m\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("md.luau"),
        include_str!("../../../plugins/notes/md.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r###"local ed = ...
        local md = require("./md")
        local function pieces(line)
            local out = {}
            for _, p in ipairs(md.inline(line)) do
                out[#out + 1] = p.kind .. ":" .. string.sub(line, p.s, p.e)
                    .. (p.target and ("->" .. p.target) or "") .. (p.url and ("@" .. p.url) or "")
            end
            return table.concat(out, " ")
        end
        ed:command("go", "", function(ed)
            local r = {}
            r[#r + 1] = pieces("see [[Big Idea#part|the idea]] and **bold** _it_ `x` #tag ==hi== [w](http://x) ~~s~~")
            r[#r + 1] = pieces("snake_case_word and 2*3*4 #123 a#b")
            local kinds = {}
            for _, l in ipairs({ "## H", "- [x] done", "  - item", "3. three", "> [!note] Hey", "---", "| a | b |", "|---|:-:|", "```lua", "" }) do
                local b = md.block(l)
                kinds[#kinds + 1] = b.kind .. (b.level or "") .. (b.done and "+" or "") .. (b.callout or "") .. (b.separator and "s" or "") .. (b.lang or "")
            end
            r[#r + 1] = table.concat(kinds, ",")
            local note = "---\ntags: x\n---\n# Title\nText [[A]] and [[b|B]] [[A#x]] #one\n```\n#notatag [[NotALink]]\n```\n- [ ] task #two\n"
            r[#r + 1] = table.concat(md.links(note), ",") .. ";" .. table.concat(md.tags(note), ",")
            local out = md.render("# Title\n\nSome **bold** and [[Note|alias]].\n- [x] done\n  - sub\n> quote\n| a | bb |\n|---|---|\n| ccc | d |\n```\ncode\n```")
            r[#r + 1] = out.text
            local l = out.links[1]
            r[#r + 1] = string.sub(out.text, l[1] + 1, l[2]) .. "->" .. l.target
            ed:notify(table.concat(r, "¦"))
        end)"###,
    )
    .unwrap();
    let (mut ed, mut plugins) = started(None);
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    ed.run_named("go", &Context::default());
    let got: Vec<String> = ed.message().split('¦').map(str::to_owned).collect();
    assert_eq!(
        got[0],
        "text:see  markup:[[ markup:Big Idea#part| link:the idea->Big Idea#part markup:]] \
         text: and  markup:** bold:bold markup:** text:  markup:_ italic:it markup:_ text:  \
         markup:` code:x markup:` text:  tag:#tag text:  markup:== mark:hi markup:== text:  \
         markup:[ link:w@http://x markup:](http://x) text:  markup:~~ strike:s markup:~~"
    );
    // `*` emphasizes inside a word, `_` does not (CommonMark).
    assert_eq!(
        got[1],
        "text:snake_case_word and 2 markup:* italic:3 markup:* text:4 #123 a#b"
    );
    assert_eq!(
        got[2],
        "heading2,task+,bullet,ordered,quotenote,hr,table,tables,fencelua,blank"
    );
    assert_eq!(got[3], "A,b;one,two");
    assert_eq!(
        got[4],
        "Title\n═════\n\nSome bold and alias.\n☑ done\n  ◦ sub\n│ quote\n│ a   │ bb │\n├─────┼────┤\n│ ccc │ d  │\n  code"
    );
    assert_eq!(got[5], "alias->Note");
}

/// A vault with Home.md and Idea.md, Home open, notes granted the vault.
fn notes_session() -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    fs::write(
        t.join("Home.md"),
        "# Home\nSee [[Idea]] and [[Missing]] #proj\n- [ ] a task\n",
    )
    .unwrap();
    fs::write(
        t.join("Idea.md"),
        "# Idea\nback to [[Home|home]] #proj #other\n",
    )
    .unwrap();
    fs::create_dir_all(t.join(".obsidian")).unwrap();
    fs::write(t.join(".obsidian/Hidden.md"), "[[Home]]").unwrap();
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.notes]\nallow = [\"fs.read:{t}\", \"fs.write:{t}\", \"open:{t}\"]\n",
            t = t.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    ed.opened(
        t.join("Home.md"),
        flash_core::file::load(&t.join("Home.md")),
    );
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    (dir, t, ed, plugins)
}

/// The focused document's text.
fn focused_text(ed: &Editor) -> String {
    ed.view_document(ed.focus().unwrap())
        .unwrap()
        .1
        .text()
        .to_string()
}

/// The focused document's styled ranges: (text, scope), sorted.
fn styled(ed: &Editor) -> Vec<(String, String)> {
    let (_, d) = ed.view_document(ed.focus().unwrap()).unwrap();
    let text = d.text().to_string();
    let mut out: Vec<(String, String)> = d
        .markers()
        .iter()
        .filter_map(|m| {
            let scope = ed.scope_name(m.decoration?)?.to_owned();
            Some((text[m.start..m.end].to_owned(), scope))
        })
        .collect();
    out.sort();
    out
}

#[test]
fn notes_style_links_follow_them_and_find_backlinks() {
    let (_d, t, mut ed, mut plugins) = notes_session();
    // Loaded by its first command; the lines on screen are styled.
    keys(&mut ed, &mut plugins, "space n f esc");
    let marks = styled(&ed);
    for want in [
        ("# ", "ui.notes.markup"),
        ("Home", "ui.notes.heading"),
        ("Idea", "ui.notes.link"),
        ("Missing", "ui.notes.link.missing"),
        ("#proj", "ui.notes.tag"),
        ("[[", "ui.notes.markup"),
    ] {
        assert!(
            marks.contains(&(want.0.to_owned(), want.1.to_owned())),
            "{want:?} in {marks:?}"
        );
    }
    // g f on [[Idea]] opens it.
    let at = focused_text(&ed).find("Idea").unwrap();
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    let opened = keys(&mut ed, &mut plugins, "g f");
    assert_eq!(opened, [t.join("Idea.md")], "{}", ed.message());
    ed.opened(
        t.join("Idea.md"),
        flash_core::file::load(&t.join("Idea.md")),
    );
    // Its backlinks: Home (not the hidden directory's note).
    keys(&mut ed, &mut plugins, "space n b");
    assert_eq!(ed.picker_title(), "Backlinks to Idea", "{}", ed.message());
    let p = ed.picker().unwrap();
    assert_eq!(p.rows().len(), 1);
    assert_eq!(p.item(0).unwrap().label, "Home");
    keys(&mut ed, &mut plugins, "esc");
    // g f on a missing note makes it.
    ed.opened(
        t.join("Home.md"),
        flash_core::file::load(&t.join("Home.md")),
    );
    let at = focused_text(&ed).find("Missing").unwrap();
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    let opened = keys(&mut ed, &mut plugins, "g f");
    assert_eq!(opened, [t.join("Missing.md")]);
    assert_eq!(
        fs::read_to_string(t.join("Missing.md")).unwrap(),
        "# Missing\n\n"
    );
    // g f off a link does what the editor's own goto-file does: here it
    // opens the word under the cursor, `#`.
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(0))
        .unwrap();
    assert_eq!(keys(&mut ed, &mut plugins, "g f"), [t.join("#")]);
}

/// Two views of one note, the second starting inside a fenced block that
/// the first also shows: the lines after the fence are not code in
/// either (a fence line styled for one view still closes the block).
#[test]
fn notes_fences_close_across_two_views_of_a_note() {
    fences_close_across_two_views("```");
}

/// The same with a fence indented by a tab (as in a list item): counted
/// above the screen as on it.
#[test]
fn notes_tab_indented_fences_count_above_the_screen() {
    fences_close_across_two_views("\t```");
}

fn fences_close_across_two_views(fence: &str) {
    let (_d, t, mut ed, mut plugins) = notes_session();
    // Loaded by its first command.
    keys(&mut ed, &mut plugins, "space n f esc");
    let mut text = String::new();
    for i in 0..60 {
        text.push_str(match i {
            12 | 14 => fence,
            13 => "code",
            _ => "prose",
        });
        text.push('\n');
    }
    let long = t.join("Long.md");
    fs::write(&long, &text).unwrap();
    ed.opened(long.clone(), flash_core::file::load(&long));
    pump(&mut ed, &mut plugins);
    ed.run_named("split", &Context::default());
    pump(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let line_at = |n: usize| text.lines().take(n).map(|l| l.len() + 1).sum::<usize>();
    // View 2 down, then up until its first line is 13, in the block.
    ed.set_selection(v, flash_core::Selection::point(line_at(55)))
        .unwrap();
    let mut n = 55;
    while ed.view(v).unwrap().top() != 13 && n > 0 {
        n -= 1;
        ed.set_selection(v, flash_core::Selection::point(line_at(n)))
            .unwrap();
    }
    assert_eq!(ed.view(v).unwrap().top(), 13);
    pump(&mut ed, &mut plugins);
    let later = ed.now().saturating_add(Duration::from_millis(50));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    let d = ed.document(ed.view(v).unwrap().doc()).unwrap();
    let mut code: Vec<usize> = d
        .markers()
        .iter()
        .filter(|m| {
            d.markers()
                .decor(m.id)
                .and_then(|x| x.line_scope)
                .and_then(|s| ed.scope_name(s))
                == Some("ui.notes.code")
        })
        .map(|m| text[..m.start].matches('\n').count())
        .collect();
    code.sort_unstable();
    assert_eq!(code, [13], "only the fenced line is code");
}

/// A task made on an empty line: the block cursor on its line break
/// (a forward range's head is past it) is that line, and its indent is
/// none.
#[test]
fn notes_task_on_an_empty_line_makes_that_line_a_task() {
    let (_d, t, mut ed, mut plugins) = notes_session();
    let p = t.join("Empty.md");
    fs::write(&p, "a\n\nb\n").unwrap();
    ed.opened(p.clone(), flash_core::file::load(&p));
    let v = ed.focus().unwrap();
    ed.set_selection(
        v,
        flash_core::Selection::single(flash_core::Range::new(2, 3)),
    )
    .unwrap();
    keys(&mut ed, &mut plugins, "space n x");
    assert_eq!(focused_text(&ed), "a\n- [ ] \nb\n", "{}", ed.message());
}

#[test]
fn notes_tasks_daily_tags_and_the_reading_view() {
    let (_d, t, mut ed, mut plugins) = notes_session();
    // A task toggled on the cursor's line, and back.
    let v = ed.focus().unwrap();
    let at = focused_text(&ed).find("a task").unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space n x");
    assert!(
        focused_text(&ed).contains("- [x] a task"),
        "{}",
        focused_text(&ed)
    );
    keys(&mut ed, &mut plugins, "space n x");
    assert!(focused_text(&ed).contains("- [ ] a task"));
    // Tags: both, with their counts.
    keys(&mut ed, &mut plugins, "space n t");
    let p = ed.picker().unwrap();
    let rows: Vec<String> = (0..p.rows().len())
        .map(|i| p.item(i).unwrap().label.clone())
        .collect();
    assert_eq!(rows, ["#other", "#proj"], "{}", ed.message());
    keys(&mut ed, &mut plugins, "esc");
    // The reading view: rendered, and following an edit.
    keys(&mut ed, &mut plugins, "space n p");
    assert_eq!(
        pane(&ed, 1),
        "Home\n════\nSee Idea and Missing #proj\n☐ a task"
    );
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(0))
        .unwrap();
    keys(&mut ed, &mut plugins, "O");
    keys(&mut ed, &mut plugins, "t o p esc");
    let later = ed.now().saturating_add(Duration::from_millis(200));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert!(pane(&ed, 1).starts_with("top\nHome\n"), "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "space n p");
    assert_eq!(ed.panels().count(), 0);
    // Today's daily note, made in daily/.
    let opened = keys(&mut ed, &mut plugins, "space n d");
    assert_eq!(opened.len(), 1, "{}", ed.message());
    assert!(opened[0].starts_with(t.join("daily")), "{opened:?}");
    let made = fs::read_to_string(&opened[0]).unwrap();
    assert!(made.starts_with("# ") && made.ends_with("\n\n"), "{made:?}");
}

// ---- Stage 14: mail, with a fake notmuch and sendmail ----

/// An executable shell script at `path`.
fn script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    std::process::Command::new("chmod")
        .args(["+x", &path.display().to_string()])
        .status()
        .unwrap();
}

/// The bundled plugins, mail granted a fake notmuch (canned JSON; its
/// calls logged) and a fake sendmail (keeps what it is given), and
/// loaded with its options pointed at them.
fn mail_session() -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let data = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/mail");
    let notmuch = t.join("notmuch");
    script(
        &notmuch,
        &format!(
            "#!/bin/sh\necho \"$@\" >> {t}/notmuch.log\ncase \"$1\" in\n\
             search) cat {d}/search.json ;;\nshow) cat {d}/show.json ;;\ntag) ;;\n\
             *) echo \"no $1\" >&2; exit 1 ;;\nesac\n",
            t = t.display(),
            d = data.display()
        ),
    );
    let sendmail = t.join("sendmail");
    script(
        &sendmail,
        &format!(
            "#!/bin/sh\necho \"$@\" >> {t}/sendargs\ncat > {t}/sent.eml\n",
            t = t.display()
        ),
    );
    let mut ed = Editor::new(160, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins]\nenabled = [\"mail\"]\n[plugins.mail]\nallow = [\"run:{}\", \"run:{}\"]\n",
            notmuch.display(),
            sendmail.display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from(""), None);
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    // Loaded (a key with no action), then pointed at the fakes.
    ed.run_named(
        "mail-do",
        &Context {
            arg: Some("none"),
            ..Context::default()
        },
    );
    pump(&mut ed, &mut plugins);
    for (name, value) in [
        ("mail-program", notmuch.display().to_string()),
        ("mail-send", sendmail.display().to_string()),
        ("mail-from", "Me <me@here>".to_owned()),
    ] {
        ed.set_option_text(flash_core::Scope::Global, name, &value)
            .unwrap();
    }
    (dir, t, ed, plugins)
}

/// The text of pane `i` of the panel with `panes` panes.
fn panel_text(ed: &Editor, panes: usize, i: usize) -> String {
    let p = ed
        .panels()
        .find(|p| p.panes.len() == panes)
        .expect("the panel");
    let v = p.panes[i - 1].0;
    ed.document(ed.view(v).unwrap().doc())
        .unwrap()
        .text()
        .to_string()
}

/// Another plugin's draft through the `mail` service, with an empty
/// body: it opens, the cursor at the body (its end).
#[test]
fn mail_composes_for_another_plugin_with_an_empty_body() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    let other = t.join("other.luau");
    fs::write(
        &other,
        r#"local ed = ...
        ed:command("other-mail", "", function(ed)
            ed:run("mail-compose")
            ed:service("mail").compose(ed, "a@b", "s", "")
        end)"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: other });
    ed.run_named("other-mail", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.run_named("other-mail", &Context::default());
    pump(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let text = focused_text(&ed);
    assert!(
        text.ends_with("--text follows this line--\n"),
        "{text:?} {}",
        ed.message()
    );
    assert_eq!(ed.cursor_position(v), Some(text.len()), "{}", ed.message());
}

#[test]
fn mail_lists_threads_reads_one_tags_and_replies() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    keys(&mut ed, &mut plugins, "space i");
    let list = panel_text(&ed, 2, 1);
    assert_eq!(
        list,
        "Today 10:00  Alice, Bob           (2) Plans\nYest. 09:00  Carol                Old news  (flagged)",
        "{}",
        ed.message()
    );
    // The thread: both messages, the HTML one as text, its attachment.
    let thread = panel_text(&ed, 2, 2);
    assert!(
        thread.starts_with("From: Alice <alice@x>\nTo: Me <me@here>\n")
            && thread.contains("\nLunch?\n")
            && thread.contains("Yes & noon")
            && thread.ends_with("[attachment: menu.pdf (application/pdf)]"),
        "{thread}"
    );
    let log = || fs::read_to_string(t.join("notmuch.log")).unwrap();
    assert!(
        log().contains(
            "search --format=json --output=summary --sort=newest-first --limit=200 tag:inbox"
        ),
        "{}",
        log()
    );
    // Read: the unread tag goes.
    keys(&mut ed, &mut plugins, "ret");
    assert!(log().contains("tag -unread -- thread:0001"), "{}", log());
    // Reply all from the thread pane: to Bob, Alice and Dan copied, me not.
    keys(&mut ed, &mut plugins, "R");
    let draft = panel_text(&ed, 1, 1);
    assert!(
        draft.starts_with(
            "From: Me <me@here>\nTo: Bob <bob@x>\nCc: alice@x, dan@x\nSubject: Re: Plans\n--text follows this line--\n"
        ),
        "{draft}"
    );
    assert!(
        draft.contains("Bob <bob@x> wrote:\n> Yes & noon"),
        "{draft}"
    );
    // The separator cannot be edited.
    let sep = draft.find("--text").unwrap();
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(sep + 2))
        .unwrap();
    keys(&mut ed, &mut plugins, "i x esc");
    assert!(ed.message().contains("read-only"), "{}", ed.message());
    // Written and sent.
    let body = draft.find("\n\nOn ").unwrap() + 1;
    ed.set_selection(v, flash_core::Selection::point(body))
        .unwrap();
    keys(
        &mut ed,
        &mut plugins,
        "i N o o n space i s space g o o d . esc",
    );
    // Sent twice before the program has run (a slow sendmail, C-c C-c
    // pressed again): it goes once.
    for _ in 0..2 {
        ed.run_named(
            "mail-do",
            &Context {
                arg: Some("send"),
                ..Context::default()
            },
        );
    }
    pump(&mut ed, &mut plugins);
    let sent = fs::read_to_string(t.join("sent.eml")).unwrap();
    assert_eq!(fs::read_to_string(t.join("sendargs")).unwrap(), "-t -i\n");
    for want in [
        "From: Me <me@here>\r\n",
        "To: Bob <bob@x>\r\n",
        "Cc: alice@x, dan@x\r\n",
        "Subject: Re: Plans\r\n",
        "In-Reply-To: <m2@x>\r\n",
        "References: <m1@x> <m2@x>\r\n",
        "Content-Type: text/plain; charset=utf-8\r\n",
        "\r\n\r\nNoon is good.\r\nOn Tue",
    ] {
        assert!(sent.contains(want), "{want:?} in {sent}");
    }
    assert!(sent.contains("\r\nMessage-ID: <") && sent.contains("\r\nDate: "));
    assert!(log().contains("tag +replied -- id:m2@x"), "{}", log());
    assert_eq!(ed.panels().count(), 1, "the draft closed");
    // Archive the thread from the list.
    let list_view = ed.panels().next().unwrap().panes[0].0;
    ed.set_focus(list_view).unwrap();
    keys(&mut ed, &mut plugins, "a");
    assert!(
        log().contains("tag -inbox -unread -- thread:0001"),
        "{}",
        log()
    );
}

/// A send that ends after another draft was opened leaves that draft
/// open (Stage 14 review round 3; the send's program is held here until
/// the second draft is open, which a fast fake sendmail never allowed).
#[test]
fn a_send_ending_after_another_draft_opened_leaves_it_open() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    keys(&mut ed, &mut plugins, "space I");
    let v = ed.focus().unwrap();
    let to = panel_text(&ed, 1, 1).find("To: ").unwrap() + 4;
    ed.set_selection(v, flash_core::Selection::point(to))
        .unwrap();
    keys(&mut ed, &mut plugins, "i a @ b esc");
    ed.run_named(
        "mail-do",
        &Context {
            arg: Some("send"),
            ..Context::default()
        },
    );
    plugins.resume_due(&mut ed);
    // The send's program, not run yet.
    let held = ed.take_requests();
    assert!(
        held.iter()
            .any(|r| matches!(r, flash_core::Request::PluginIo { .. })),
        "{held:?}"
    );
    keys(&mut ed, &mut plugins, "space I");
    let draft = panel_text(&ed, 1, 1);
    assert!(draft.contains("To: \n"), "a new, empty draft: {draft}");
    for r in held {
        if let flash_core::Request::PluginIo { by, ticket, op } = r {
            plugins.serve_io(&mut ed, by, ticket, op, None);
        }
    }
    pump(&mut ed, &mut plugins);
    assert!(
        fs::read_to_string(t.join("sent.eml"))
            .unwrap()
            .contains("To: a@b\r\n")
    );
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    assert_eq!(panel_text(&ed, 1, 1), draft, "the new draft stayed");
}

#[test]
fn a_mail_without_a_recipient_is_not_sent() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    keys(&mut ed, &mut plugins, "space I");
    keys(&mut ed, &mut plugins, "C-c C-c");
    assert_eq!(ed.message(), "mail: no To");
    assert!(!t.join("sent.eml").exists());
    // A subject with non-ASCII is an encoded word.
    let v = ed.focus().unwrap();
    let text = panel_text(&ed, 1, 1);
    let to = text.find("To: ").unwrap() + 4;
    ed.set_selection(v, flash_core::Selection::point(to))
        .unwrap();
    keys(&mut ed, &mut plugins, "i a @ b esc");
    let text = panel_text(&ed, 1, 1);
    let subject = text.find("Subject: ").unwrap() + 9;
    ed.set_selection(v, flash_core::Selection::point(subject))
        .unwrap();
    keys(&mut ed, &mut plugins, "i é esc C-c C-c");
    let sent = fs::read_to_string(t.join("sent.eml")).unwrap();
    assert!(sent.contains("To: a@b\r\n"), "{sent}");
    assert!(sent.contains("Subject: =?UTF-8?B?w6k=?=\r\n"), "{sent}");
}

#[test]
fn the_agent_asks_through_its_prompt() {
    let (_d, _t, fake, mut ed, mut plugins, rx) = agent_session();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    keys(&mut ed, &mut plugins, "i");
    assert!(ed.prompt().is_some(), "{}", ed.message());
    keys(&mut ed, &mut plugins, "h i ret");
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("turns")
    });
    assert!(pane(&ed, 1).contains("▶ You"), "{}", pane(&ed, 1));
}

// ---- Stage 14: :lua (eval-expression) ----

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

// ---- Stage 13b T4: ed:spawn jobs ----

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

/// Pumps plugin work and job events until `done` holds (or 5 s pass).
fn until(
    ed: &mut Editor,
    plugins: &mut Plugins,
    rx: &std::sync::mpsc::Receiver<(Owner, u64, flash_core::procjob::JobEvent)>,
    done: impl Fn(&Editor) -> bool,
) {
    let start = std::time::Instant::now();
    while !done(ed) {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{} / {:?}",
            ed.message(),
            ed.panels().next().map(|_| pane(ed, 1))
        );
        pump(ed, plugins);
        while let Ok((o, id, e)) = rx.try_recv() {
            plugins.job_event(o, id, e);
        }
        // Timers due now (a plugin's `ed:after(0, ...)`).
        ed.tick_at(ed.now());
        pump(ed, plugins);
        std::thread::sleep(Duration::from_millis(2));
    }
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

// ---- Stage 13e: CP, the cptui port ----

const CP_ALLOW: &str = "allow = [\"fs.read:~/cp\", \"fs.write:~/cp\", \"open:~/cp\", \"save\", \"fs.read:~/.cache/cptui\", \"fs.write:~/.cache/cptui\", \"run:~/.cache/cptui/bin/\", \"run:g++\", \"run:python3\"]";

/// A home with a cptui workspace (`~/cp`) holding problem `Sum` (Python,
/// cptui's layout) with `tests`; the editor showing its source, the CP
/// plugin granted (or `config` instead).
fn cp_session(
    source: &str,
    tests: &[(&str, &str)],
    config: Option<&str>,
) -> (tempfile::TempDir, PathBuf, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let home = fs::canonicalize(dir.path()).unwrap();
    let p = home.join("cp/Sum");
    fs::create_dir_all(p.join("tests")).unwrap();
    fs::create_dir_all(p.join(".cptui")).unwrap();
    fs::write(
        p.join(".cptui/problem.toml"),
        "id = \"SUM\"\nname = \"Sum\"\ngroup = \"\"\nurl = \"https://example.com/sum\"\ninteractive = false\nmemory_limit_mb = 256\ntime_limit_ms = 1000\nstatus = \"Unopened\"\nsource = \"main.py\"\nbatch_id = \"\"\n",
    )
    .unwrap();
    fs::write(p.join("main.py"), source).unwrap();
    for (n, (input, output)) in tests.iter().enumerate() {
        fs::write(p.join(format!("tests/{}.in", n + 1)), input).unwrap();
        fs::write(p.join(format!("tests/{}.out", n + 1)), output).unwrap();
    }
    let mut ed = Editor::new(140, 44);
    crate::bundled::register(&mut ed);
    let config = config.map_or_else(|| format!("[plugins.cp]\n{CP_ALLOW}\n"), str::to_owned);
    ed.load_config("config.toml", Some(&config));
    assert_eq!(ed.config_errors(), []);
    // Loaded from disk, as Flash opens a file.
    let loaded = flash_core::file::load(&p.join("main.py")).unwrap();
    ed.open_document(flash_core::Document::from_loaded(loaded, p.join("main.py")));
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: home.clone(),
        start: home.clone(),
        trash: home.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    (dir, home, p, ed, plugins)
}

/// The verdict column of the results view's test rows.
fn cp_verdicts(ed: &Editor) -> Vec<String> {
    pane(ed, 1)
        .lines()
        // The title, a blank line, then the rows up to the next blank one.
        .skip(2)
        .take_while(|l| !l.is_empty())
        .filter_map(|l| {
            let rest = l.strip_prefix("> ").or_else(|| l.strip_prefix("  "))?;
            let mut w = rest.split_whitespace();
            w.next()?.parse::<usize>().ok()?;
            w.next().map(str::to_owned)
        })
        .collect()
}

const SUM: &str = "import sys, time\na, b = map(int, sys.stdin.read().split())\nif a == 7: time.sleep(10)\nif a == 0: sys.exit(3)\nprint(3 if a == 1 else a + b)\n";

#[test]
fn cp_judges_a_problem_ac_wa_tle_re_and_q_closes_the_results() {
    let (_d, _home, _p, mut ed, mut plugins) = cp_session(
        SUM,
        &[
            ("2 3\n", "5\n"),
            ("1 1\n", "2\n"),
            ("7 7\n", "14\n"),
            ("0 0\n", "0\n"),
        ],
        None,
    );
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(
        cp_verdicts(&ed),
        ["AC", "WA", "TLE", "RE"],
        "{}\n{}",
        ed.message(),
        pane(&ed, 1)
    );
    let shown = pane(&ed, 1);
    assert!(shown.starts_with("Sum\n"), "{shown}");
    assert!(shown.contains("INPUT #1\n2 3"), "{shown}");
    // The results view has the focus: j selects the next test, q closes.
    keys(&mut ed, &mut plugins, "j");
    assert!(pane(&ed, 1).contains("INPUT #2\n1 1"));
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
    // space c p v shows it again; esc closes it too.
    keys(&mut ed, &mut plugins, "space c p v");
    assert_eq!(ed.panels().count(), 1);
    keys(&mut ed, &mut plugins, "esc");
    assert_eq!(ed.panels().count(), 0);
}

/// The Sum session with its source opened by a relative path, as `flash
/// main.py` opens it: through `..` from the start directory (the process's
/// working directory, where a save writes it), the original view closed.
/// The buffer is then edited so its answer is wrong.
fn cp_relative_session(
    tests: &[(&str, &str)],
) -> (
    tempfile::TempDir,
    PathBuf,
    Editor,
    Plugins,
    flash_core::ViewId,
) {
    let (d, home, p, mut ed, mut plugins) = cp_session(SUM, tests, None);
    let cwd = std::env::current_dir().unwrap();
    plugins.set_places(crate::files::Places {
        home: home.clone(),
        start: cwd.clone(),
        trash: home.join(".trash"),
    });
    let up = "../".repeat(cwd.components().count() - 1);
    let rel = PathBuf::from(format!(
        "{up}{}",
        p.join("main.py").to_str().unwrap().trim_start_matches('/')
    ));
    let old = ed.focus().unwrap();
    let old_doc = ed.view(old).unwrap().doc();
    let loaded = flash_core::file::load(&rel).unwrap();
    let v = ed.open_document(flash_core::Document::from_loaded(loaded, rel));
    let doc = ed.view(v).unwrap().doc();
    ed.close_document(old_doc).unwrap();
    assert_eq!(ed.focus(), Some(v));
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = flash_core::ChangeSet::from_edits(len, [(len..len, "print(0)\n")]).unwrap();
    ed.commit(v, flash_core::Transaction::new(c, None)).unwrap();
    (d, p, ed, plugins, v)
}

/// Review of 13e: cp-run compared the view's path, as it was opened
/// (`main.py`, `./main.py`, `../x/main.py`), with the problem's absolute
/// one, so it never saved such a source and judged the file on disk.
#[test]
fn cp_run_saves_a_source_opened_by_a_relative_path() {
    let (_d, p, mut ed, mut plugins, v) = cp_relative_session(&[("2 3\n", "5\n")]);
    ed.run_named("cp-run", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(
        fs::read_to_string(p.join("main.py"))
            .unwrap()
            .ends_with("print(0)\n"),
        "saved first: {}",
        ed.message()
    );
    assert!(
        !ed.document(ed.view(v).unwrap().doc())
            .unwrap()
            .is_modified()
    );
    assert_eq!(cp_verdicts(&ed), ["WA"], "{}", ed.message());
}

/// Review of 13e: a cp-run whose save failed stayed pending, and a later
/// save of the buffer (after more edits) started that old run unasked.
#[test]
fn cp_a_run_whose_save_failed_is_not_started_by_a_later_save() {
    use std::os::unix::fs::PermissionsExt;
    let (_d, p, mut ed, mut plugins, v) = cp_relative_session(&[("2 3\n", "5\n")]);
    let source = p.join("main.py");
    fs::set_permissions(&source, fs::Permissions::from_mode(0o444)).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o555)).unwrap();
    ed.run_named("cp-run", &Context::default());
    pump(&mut ed, &mut plugins);
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    fs::set_permissions(&source, fs::Permissions::from_mode(0o644)).unwrap();
    assert!(
        ed.document(ed.view(v).unwrap().doc())
            .unwrap()
            .is_modified(),
        "the save failed: {}",
        ed.message()
    );
    assert_eq!(ed.panels().count(), 0);
    // More edits, then a plain save: no run.
    let doc = ed.view(v).unwrap().doc();
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = flash_core::ChangeSet::from_edits(len, [(len..len, "\n")]).unwrap();
    ed.commit(v, flash_core::Transaction::new(c, None)).unwrap();
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(!ed.document(doc).unwrap().is_modified(), "{}", ed.message());
    assert_eq!(ed.panels().count(), 0, "no run started");
}

/// Review of 13e: `:cp-delete two` fell back to the selected testcase (or
/// 1) and asked to delete it.
#[test]
fn cp_a_testcase_argument_that_is_not_a_number_is_refused() {
    let (_d, _home, _p, mut ed, mut plugins) = cp_session(SUM, &[("2 3\n", "5\n")], None);
    for cmd in ["cp-delete", "cp-run", "cp-edit", "cp-duplicate"] {
        ed.run_named(
            cmd,
            &Context {
                arg: Some("two"),
                ..Context::default()
            },
        );
        pump(&mut ed, &mut plugins);
        assert!(
            ed.message().contains("Enter a valid testcase number"),
            "{cmd}: {}",
            ed.message()
        );
        assert_eq!(ed.panels().count(), 0, "{cmd}");
    }
}

#[test]
fn cp_without_its_grants_says_what_to_allow() {
    let (_d, _home, _p, mut ed, mut plugins) = cp_session(SUM, &[("2 3\n", "5\n")], Some(""));
    keys(&mut ed, &mut plugins, "space t");
    assert!(
        ed.message().contains("may not") && ed.message().contains("[plugins.cp] allow"),
        "{}",
        ed.message()
    );
}

#[test]
fn cp_compiles_cpp_and_reports_a_compile_error() {
    if crate::procs::find_on_path("g++").is_none() {
        eprintln!("skipped: no g++");
        return;
    }
    let (_d, _home, p, mut ed, mut plugins) = cp_session("x", &[("1\n", "1\n")], None);
    // The problem's source is C++ now.
    let meta = fs::read_to_string(p.join(".cptui/problem.toml"))
        .unwrap()
        .replace("main.py", "main.cpp");
    fs::write(p.join(".cptui/problem.toml"), meta).unwrap();
    fs::write(
        p.join("main.cpp"),
        "#include <iostream>\nint main(){int n;std::cin>>n;std::cout<<n;}\n",
    )
    .unwrap();
    // Run from the source itself: main.py beside it is not this problem's.
    let cpp = p.join("main.cpp");
    ed.open_document(flash_core::Document::from_loaded(
        flash_core::file::load(&cpp).unwrap(),
        cpp,
    ));
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(
        cp_verdicts(&ed),
        ["AC"],
        "{}\n{}",
        ed.message(),
        pane(&ed, 1)
    );
    fs::write(p.join("main.cpp"), "int main( {\n").unwrap();
    keys(&mut ed, &mut plugins, "q space t");
    assert_eq!(cp_verdicts(&ed), ["CE"]);
    assert!(pane(&ed, 1).contains("COMPILE ERROR"), "{}", pane(&ed, 1));
}

#[test]
fn cp_testcases_are_added_edited_duplicated_and_deleted_in_cptuis_files() {
    let (_d, _home, p, mut ed, mut plugins) = cp_session(SUM, &[("2 3\n", "5\n")], None);
    // A new testcase in the editor: input, C-tab, expected, C-q.
    keys(&mut ed, &mut plugins, "space c p a");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    keys(&mut ed, &mut plugins, "4 space 4 C-tab 8 C-q");
    assert_eq!(ed.panels().count(), 0, "{}", ed.message());
    assert_eq!(fs::read_to_string(p.join("tests/2.in")).unwrap(), "4 4");
    assert_eq!(fs::read_to_string(p.join("tests/2.out")).unwrap(), "8");
    let index = fs::read_to_string(p.join("tests/tests.json")).unwrap();
    assert!(index.contains("\"custom\""), "{index}");
    // Run all; in the results view, y duplicates the selected one.
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(cp_verdicts(&ed), ["AC", "AC"], "{}", pane(&ed, 1));
    keys(&mut ed, &mut plugins, "j y");
    assert_eq!(cp_verdicts(&ed).len(), 3, "{}", pane(&ed, 1));
    assert_eq!(fs::read_to_string(p.join("tests/3.in")).unwrap(), "4 4");
    // d deletes the selected one, once confirmed.
    keys(&mut ed, &mut plugins, "d y");
    assert_eq!(
        cp_verdicts(&ed).len(),
        2,
        "{} {}",
        ed.message(),
        pane(&ed, 1)
    );
    assert!(!p.join("tests/3.in").exists());
}

#[test]
fn cp_convert_runs_the_original_file_without_moving_it() {
    let (_d, home, _, mut ed, mut plugins) = cp_session(SUM, &[], None);
    for (name, source) in [
        ("solve.py", "print(int(input()) * 2)\n"),
        (
            "solve.cpp",
            "#include <iostream>\nint main(){int x;std::cin>>x;std::cout<<2*x;}\n",
        ),
    ] {
        let path = home.join(name);
        fs::write(&path, source).unwrap();
        ed.open_document(flash_core::Document::from_loaded(
            flash_core::file::load(&path).unwrap(),
            path.clone(),
        ));
        keys(&mut ed, &mut plugins, "space c p c space c p a");
        assert_eq!(ed.panels().count(), 1, "{}", ed.message());
        keys(&mut ed, &mut plugins, "3 C-tab 6 C-q space c p c space t");
        assert_eq!(cp_verdicts(&ed), ["AC"], "{}", pane(&ed, 1));
        keys(&mut ed, &mut plugins, "q");
        assert_eq!(fs::read_to_string(path).unwrap(), source);
    }
    assert!(!home.join("tests").exists());
}

/// The owner's report (2026-12-02): `space c p o` from a file outside the
/// workspace (Flash's own repository) failed: the open file was looked
/// up for its problem to sort by, and `cp` may not read there.
#[test]
fn cp_open_picks_a_problem_from_a_file_outside_the_workspace() {
    let (_d, home, p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let elsewhere = home.join("proj/src/main.rs");
    fs::create_dir_all(elsewhere.parent().unwrap()).unwrap();
    fs::write(&elsewhere, "fn main() {}\n").unwrap();
    ed.open_document(flash_core::Document::from_loaded(
        flash_core::file::load(&elsewhere).unwrap(),
        elsewhere.clone(),
    ));
    keys(&mut ed, &mut plugins, "space c p o");
    assert_eq!(ed.picker_title(), "CP problems", "{}", ed.message());
    let opened = keys(&mut ed, &mut plugins, "ret");
    assert_eq!(opened, [p.join("main.py")], "{}", ed.message());
}

/// The owner's report (2026-12-02): `space c p o` listed one problem. cptui
/// had made the workspace `~/cp` itself a problem (for `~/cp/main.cpp`),
/// and the scan stopped at the first problem it found: the root.
#[test]
fn cp_open_lists_the_problems_inside_a_workspace_that_is_one_too() {
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let ws = home.join("cp");
    fs::create_dir_all(ws.join(".cptui")).unwrap();
    fs::write(
        ws.join(".cptui/problem.toml"),
        "id = \"CP\"\nname = \"cp\"\nsource = \"main.cpp\"\n",
    )
    .unwrap();
    fs::create_dir_all(ws.join("B/.cptui")).unwrap();
    fs::write(
        ws.join("B/.cptui/problem.toml"),
        "id = \"B\"\nname = \"B. Two\"\nsource = \"main.py\"\n",
    )
    .unwrap();
    keys(&mut ed, &mut plugins, "space c p o");
    assert_eq!(ed.picker_title(), "CP problems", "{}", ed.message());
    let p = ed.picker().unwrap();
    let mut rows: Vec<String> = (0..p.rows().len())
        .map(|i| p.item(i).unwrap().label.clone())
        .collect();
    rows.sort();
    assert_eq!(rows, ["B. Two", "Sum", "cp"]);
}

/// The owner's report: cptui had made `~/cp` itself a C++ problem
/// (`source = "main.cpp"`), so converting and running `~/cp/main.py`
/// compiled `~/cp/main.cpp` every time. A source file that is not its
/// enclosing problem's source is its own, attached, problem.
#[test]
fn cp_convert_a_file_beside_another_problems_source_runs_that_file() {
    let (_d, home, _, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let ws = home.join("cp");
    fs::create_dir_all(ws.join(".cptui")).unwrap();
    fs::write(
        ws.join(".cptui/problem.toml"),
        "id = \"main\"\nname = \"main\"\ngroup = \"Local\"\nurl = \"\"\ninteractive = false\nmemory_limit_mb = 0\ntime_limit_ms = 0\nstatus = \"Unopened\"\nsource = \"main.cpp\"\nbatch_id = \"\"\nlocal_problem = true\n",
    )
    .unwrap();
    let cpp = "#include <iostream>\nint main(){std::cout<<\"wrong\";}\n";
    fs::write(ws.join("main.cpp"), cpp).unwrap();
    let path = ws.join("main.py");
    fs::write(&path, "print(int(input()) * 2)\n").unwrap();
    ed.open_document(flash_core::Document::from_loaded(
        flash_core::file::load(&path).unwrap(),
        path.clone(),
    ));
    // Unconverted, a run refuses rather than judging main.cpp.
    keys(&mut ed, &mut plugins, "space t");
    assert!(ed.message().contains("cp-convert"), "{}", ed.message());
    keys(&mut ed, &mut plugins, "space c p c space c p a");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    keys(&mut ed, &mut plugins, "3 C-tab 6 C-q space c p c space t");
    assert_eq!(cp_verdicts(&ed), ["AC"], "{}", pane(&ed, 1));
    // The C++ problem is left as it was.
    assert!(!ws.join("tests").exists());
    assert_eq!(fs::read_to_string(ws.join("main.cpp")).unwrap(), cpp);
}

#[test]
fn cp_new_makes_a_problem_in_the_workspace_as_cptui_does() {
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    ed.run_named(
        "cp-new",
        &Context {
            arg: Some("B. Two Words"),
            ..Context::default()
        },
    );
    let opened = pump(&mut ed, &mut plugins);
    let dir = home.join("cp/B.-Two-Words");
    assert_eq!(opened, [dir.join("main.cpp")], "{}", ed.message());
    assert_eq!(
        fs::read_to_string(dir.join(".cptui/problem.toml")).unwrap(),
        "id = \"B\"\nname = \"B. Two Words\"\ngroup = \"\"\nurl = \"\"\ninteractive = false\nmemory_limit_mb = 0\ntime_limit_ms = 0\nstatus = \"Unopened\"\nsource = \"main.cpp\"\nbatch_id = \"\"\n"
    );
    assert!(
        fs::read_to_string(dir.join("main.cpp"))
            .unwrap()
            .contains("void solve()")
    );
    assert_eq!(
        fs::read_to_string(dir.join("tests/tests.json")).unwrap(),
        "{\"entries\":[]}"
    );
}

/// Review of 13e: a problem received again (a second Competitive
/// Companion click, a contest re-sent, or `cp-new` of the same name) kept
/// only the new samples, deleting the user's custom testcases, and reset
/// its status. Its custom tests and status are kept (owner, 2026-11-30);
/// with no new samples, the old ones stay too.
#[test]
fn cp_a_problem_received_again_keeps_its_custom_tests_and_status() {
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let new = |ed: &mut Editor, plugins: &mut Plugins| {
        ed.run_named(
            "cp-new",
            &Context {
                arg: Some("C. Again"),
                ..Context::default()
            },
        );
        pump(ed, plugins);
    };
    new(&mut ed, &mut plugins);
    let dir = home.join("cp/C.-Again");
    let tests = dir.join("tests");
    fs::write(tests.join("1.in"), "1\n").unwrap();
    fs::write(tests.join("1.out"), "1\n").unwrap();
    fs::write(tests.join("2.in"), "5\n").unwrap();
    fs::write(tests.join("2.out"), "6\n").unwrap();
    fs::write(
        tests.join("tests.json"),
        "{\"entries\":[{\"number\":1,\"type\":\"sample\"},{\"number\":2,\"type\":\"custom\"}]}",
    )
    .unwrap();
    let meta = dir.join(".cptui/problem.toml");
    let solved = fs::read_to_string(&meta)
        .unwrap()
        .replace("status = \"Unopened\"", "status = \"Solved\"");
    fs::write(&meta, &solved).unwrap();
    new(&mut ed, &mut plugins);
    assert_eq!(
        fs::read_to_string(&meta).unwrap(),
        solved,
        "{}",
        ed.message()
    );
    assert_eq!(fs::read_to_string(tests.join("1.in")).unwrap(), "1\n");
    assert_eq!(fs::read_to_string(tests.join("2.in")).unwrap(), "5\n");
    assert_eq!(fs::read_to_string(tests.join("2.out")).unwrap(), "6\n");
    assert_eq!(
        fs::read_to_string(tests.join("tests.json")).unwrap(),
        "{\"entries\":[{\"number\":1,\"type\":\"sample\"},{\"number\":2,\"type\":\"custom\"}]}"
    );
}

/// Review of 13e: runs of two problems could overlap, and cp-stop of one
/// (`ed:stop_runs`, every run of the plugin's) killed the other, judged
/// RE. One run at a time; cp-stop stops it from any problem.
#[test]
fn cp_runs_one_problem_at_a_time_and_stop_cancels_it_from_another() {
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[("7 7\n", "14\n")], None);
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_procs(crate::procs::Procs::new(move |d| tx.send(d).is_ok()));
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(cp_verdicts(&ed), ["RUNNING"]);
    // Problem B, its source shown.
    let b = home.join("cp/B");
    fs::create_dir_all(b.join("tests")).unwrap();
    fs::create_dir_all(b.join(".cptui")).unwrap();
    fs::write(
        b.join(".cptui/problem.toml"),
        "id = \"B\"\nname = \"B\"\ngroup = \"\"\nurl = \"https://example.com/b\"\ninteractive = false\nmemory_limit_mb = 256\ntime_limit_ms = 1000\nstatus = \"Unopened\"\nsource = \"main.py\"\nbatch_id = \"\"\n",
    )
    .unwrap();
    fs::write(b.join("main.py"), "print(1)\n").unwrap();
    fs::write(b.join("tests/1.in"), "").unwrap();
    fs::write(b.join("tests/1.out"), "1\n").unwrap();
    let loaded = flash_core::file::load(&b.join("main.py")).unwrap();
    ed.open_document(flash_core::Document::from_loaded(loaded, b.join("main.py")));
    ed.run_named("cp-run", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(ed.message().contains("already running"), "{}", ed.message());
    ed.run_named("cp-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    for _ in 0..5 {
        let Ok(done) = rx.recv_timeout(Duration::from_secs(5)) else {
            break;
        };
        plugins.deliver(done.owner, done.ticket, done.answer);
        pump(&mut ed, &mut plugins);
        if cp_verdicts(&ed).iter().all(|v| v != "RUNNING") {
            break;
        }
    }
    assert_eq!(cp_verdicts(&ed), ["CANCELLED"], "{}", pane(&ed, 1));
}

#[test]
fn cp_stop_cancels_a_run() {
    let (_d, _home, _p, mut ed, mut plugins) =
        cp_session(SUM, &[("7 7\n", "14\n"), ("2 3\n", "5\n")], None);
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_procs(crate::procs::Procs::new(move |d| tx.send(d).is_ok()));
    keys(&mut ed, &mut plugins, "space t");
    // The first test sleeps; stop it.
    std::thread::sleep(Duration::from_millis(200));
    ed.run_named("cp-stop", &Context::default());
    pump(&mut ed, &mut plugins);
    for _ in 0..5 {
        let Ok(done) = rx.recv_timeout(Duration::from_secs(5)) else {
            break;
        };
        plugins.deliver(done.owner, done.ticket, done.answer);
        pump(&mut ed, &mut plugins);
        if cp_verdicts(&ed).iter().all(|v| v != "RUNNING") {
            break;
        }
    }
    assert_eq!(
        cp_verdicts(&ed),
        ["CANCELLED", "CANCELLED"],
        "{}",
        pane(&ed, 1)
    );
}

#[test]
fn cp_receiver_imports_a_competitive_companion_task() {
    use std::io::{Read, Write};
    if crate::procs::find_on_path("python3").is_none() {
        eprintln!("skipped: no python3");
        return;
    }
    let (_d, home, _p, mut ed, mut plugins) = cp_session(SUM, &[], None);
    let (jtx, jrx) = std::sync::mpsc::channel();
    plugins.set_jobs(crate::procs::Jobs::new(move |o, id, e| {
        jtx.send((o, id, e)).is_ok()
    }));
    // A free port.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    keys(&mut ed, &mut plugins, "space c p h q");
    ed.set_option_text(Scope::Global, "cp-port", &port.to_string())
        .unwrap();
    ed.set_option_text(Scope::Global, "cp-open-on-receive", "false")
        .unwrap();
    keys(&mut ed, &mut plugins, "space c p i");
    let started = std::time::Instant::now();
    while !ed.message().contains("receiving on") {
        assert!(
            started.elapsed() < Duration::from_secs(10),
            "{}",
            ed.message()
        );
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    // Competitive Companion's POST, from another thread.
    let body = r#"{"name":"A. Hello","group":"Codeforces - Round 1","url":"https://codeforces.com/contest/1/problem/A","timeLimit":1000,"memoryLimit":256,"tests":[{"input":"1\n","output":"1\n"}],"batch":{"id":"b1","size":1}}"#;
    let client = std::thread::spawn(move || {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            s,
            "POST / HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    });
    while !client.is_finished() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{}",
            ed.message()
        );
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    let answer = client.join().unwrap();
    assert!(answer.starts_with("HTTP/1.0 200"), "{answer}");
    let dir = home.join("cp/A.-Hello");
    assert_eq!(fs::read_to_string(dir.join("tests/1.in")).unwrap(), "1\n");
    let meta = fs::read_to_string(dir.join(".cptui/problem.toml")).unwrap();
    assert!(
        meta.contains("url = \"https://codeforces.com/contest/1/problem/A\""),
        "{meta}"
    );
    assert!(
        ed.message().contains("imported A. Hello"),
        "{}",
        ed.message()
    );
    // The browser extension's solutions: matched to the problem by its URL;
    // an image-only one saved, its OCR's error beside it (no secret here).
    let png = "iVBORw0KGgo="; // the PNG signature, 8 bytes
    let body = format!(
        r#"{{"problem":{{"platform":"Codeforces","contest_id":1,"index":"a","title":"Hello"}},"files":[{{"submission_id":42,"handle":"tourist","ext":"cpp","source":"int main(){{}}"}},{{"submission_id":43,"handle":"x","image_base64":"{png}","image_mime":"image/png"}}]}}"#
    );
    let client = std::thread::spawn(move || {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(
            s,
            "POST /solutions HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nOrigin: chrome-extension://abc\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        )
        .unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    });
    let solutions = dir.join("solutions");
    while !client.is_finished() || !solutions.join("x_43.ocr-error.txt").exists() {
        assert!(
            started.elapsed() < Duration::from_secs(20),
            "{}",
            ed.message()
        );
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(client.join().unwrap().starts_with("HTTP/1.0 202"));
    assert_eq!(
        fs::read_to_string(solutions.join("tourist_42.cpp")).unwrap(),
        "int main(){}"
    );
    assert_eq!(
        fs::read(solutions.join("x_43.png")).unwrap(),
        b"\x89PNG\r\n\x1a\n"
    );
    // A browser page of another site is refused.
    let refused = std::thread::spawn(move || {
        let mut s = std::net::TcpStream::connect(("127.0.0.1", port)).unwrap();
        write!(s, "POST /solutions HTTP/1.0\r\nHost: 127.0.0.1:{port}\r\nOrigin: https://evil.example\r\nContent-Length: 2\r\n\r\n{{}}").unwrap();
        let mut out = String::new();
        s.read_to_string(&mut out).unwrap();
        out
    });
    while !refused.is_finished() {
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(refused.join().unwrap().starts_with("HTTP/1.0 403"));
    let wait = |ed: &mut Editor, plugins: &mut Plugins, what: &str| {
        let since = std::time::Instant::now();
        while !ed.message().contains(what) {
            assert!(
                since.elapsed() < Duration::from_secs(10),
                "{}",
                ed.message()
            );
            while let Ok((o, id, e)) = jrx.try_recv() {
                plugins.job_event(o, id, e);
            }
            pump(ed, plugins);
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    // Review of 13e: a bridge that dies unasked (the output cap kills a
    // long-lived job) is said, not silently gone.
    let bridge = fs::read_dir("/proc")
        .unwrap()
        .filter_map(|e| {
            let e = e.ok()?;
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let cmd = fs::read(e.path().join("cmdline")).ok()?;
            let needle = format!("--port\0{port}\0");
            cmd.windows(needle.len())
                .any(|w| w == needle.as_bytes())
                .then_some(pid)
        })
        .next()
        .expect("the bridge's process");
    assert!(
        std::process::Command::new("kill")
            .args(["-KILL", &bridge.to_string()])
            .status()
            .unwrap()
            .success()
    );
    wait(&mut ed, &mut plugins, "stopped unexpectedly");
    // Started again; stopped and at once started again, the old bridge's
    // late exit does not take the new one's place.
    keys(&mut ed, &mut plugins, "space c p i");
    wait(&mut ed, &mut plugins, "receiving on");
    keys(&mut ed, &mut plugins, "space c p x space c p i");
    wait(&mut ed, &mut plugins, "receiving on");
    for _ in 0..50 {
        while let Ok((o, id, e)) = jrx.try_recv() {
            plugins.job_event(o, id, e);
        }
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(10));
    }
    keys(&mut ed, &mut plugins, "space c p ?");
    assert!(
        ed.message().contains("receiving on port"),
        "{}",
        ed.message()
    );
    keys(&mut ed, &mut plugins, "space c p x");
    assert_eq!(ed.message(), "cp: receiver stopped");
    keys(&mut ed, &mut plugins, "space c p ?");
    assert_eq!(ed.message(), "cp: receiver stopped");
}

// ---- Stage 13d-1 T1: secrets ----

#[test]
fn secrets_need_their_grant_and_come_from_env_or_file() {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    fs::write(t.join("token"), "s3cr3t-file\nsecond line\n").unwrap();
    let plugin = t.join("p.luau");
    fs::write(
        &plugin,
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local out = {}
                for _, name in { "f", "h", "unset", "none", "nogrant" } do
                    local v, why = ed:secret(name)
                    table.insert(out, name .. "=" .. tostring(v and #v or why))
                end
                FILE = ed:secret("f")
                ed:notify(table.concat(out, ";"))
            end)
        end)
        ed:command("file", "", function(ed) ed:notify(FILE) end)"#,
    )
    .unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[secrets]\nf = {{ file = \"~/token\" }}\nh = {{ env = \"HOME\" }}\n\
             unset = {{ env = \"FLASH_TEST_SURELY_UNSET_VAR\" }}\nnogrant = {{ env = \"HOME\" }}\n\
             [plugins.p]\npath = \"{}\"\nallow = [\"secret:f\", \"secret:h\", \"secret:unset\", \"secret:none\"]\n",
            plugin.display(),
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
    let home_len = std::env::var("HOME").unwrap().len();
    let message = ed.message().to_owned();
    assert!(message.starts_with(&format!("f=11;h={home_len};unset=secret unset: the environment variable FLASH_TEST_SURELY_UNSET_VAR is unset;none=secret none: not configured")), "{message}");
    assert!(
        message.contains("nogrant=plugin p may not read the secret nogrant"),
        "{message}"
    );
    assert!(
        !message.contains("s3cr3t"),
        "no value in a refusal: {message}"
    );
    ed.run_named("file", &Context::default());
    assert_eq!(ed.message(), "s3cr3t-file", "the first line, trimmed");
}

#[test]
fn a_secret_value_is_redacted_in_debug_output() {
    let v = flash_core::SecretValue("hunter2".into());
    let shown = format!("{:?}", flash_core::IoAnswer::Secret(Ok(v)));
    assert!(!shown.contains("hunter2"), "{shown}");
    assert!(shown.contains("7 bytes"), "{shown}");
}

// ---- Stage 13d-1 T2: HTTP through curl ----

/// A listener on 127.0.0.1 answering one request with `response`; the
/// request it read comes back on the channel.
fn one_shot_server(response: &'static str) -> (u16, std::sync::mpsc::Receiver<String>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        // Headers, then a body of Content-Length bytes.
        loop {
            let n = s.read(&mut buf).unwrap_or(0);
            if n == 0 {
                break;
            }
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got).to_string();
            if let Some(end) = text.find("\r\n\r\n") {
                let len = text
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap_or(0))
                    })
                    .unwrap_or(0);
                if got.len() >= end + 4 + len {
                    break;
                }
            }
        }
        s.write_all(response.as_bytes()).unwrap();
        tx.send(String::from_utf8_lossy(&got).into_owned()).unwrap();
    });
    (port, rx)
}

fn http_session(script: &str, allow: &str) -> (tempfile::TempDir, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let plugin = t.join("p.luau");
    fs::write(&plugin, script).unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [{allow}]\n",
            plugin.display()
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
    (dir, ed, plugins)
}

#[test]
fn http_end_to_end_through_curl() {
    if crate::procs::find_on_path("curl").is_none() {
        eprintln!("skipped: no curl");
        return;
    }
    let (port, request) = one_shot_server(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nContent-Length: 11\r\nConnection: close\r\n\r\n{\"ok\":true}",
    );
    let script = format!(
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local r, why = ed:http{{
                    url = "http://127.0.0.1:{port}/v1/ocr",
                    headers = {{ Authorization = "Bearer hunter2", ["Content-Type"] = "application/json" }},
                    body = '{{"q":"x"}}',
                }}
                if not r then ed:notify("failed: " .. why) return end
                ed:notify(r.status .. "|" .. r.headers["content-type"] .. "|" .. r.headers["set-cookie"] .. "|" .. r.body)
            end)
        end)"#
    );
    let (_dir, mut ed, mut plugins) = http_session(&script, "\"net:127.0.0.1\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.message(), "200|application/json|a=1, b=2|{\"ok\":true}");
    let got = request.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(got.starts_with("POST /v1/ocr HTTP/1.1\r\n"), "{got}");
    assert!(got.contains("Authorization: Bearer hunter2\r\n"), "{got}");
    assert!(got.ends_with("\r\n\r\n{\"q\":\"x\"}"), "{got}");
}

#[test]
fn http_returns_a_redirect_and_refuses_ungranted_hosts() {
    if crate::procs::find_on_path("curl").is_none() {
        eprintln!("skipped: no curl");
        return;
    }
    let (port, _request) = one_shot_server(
        "HTTP/1.1 302 Found\r\nLocation: https://elsewhere.example/\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
    );
    let script = format!(
        r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local r = ed:http{{ url = "http://127.0.0.1:{port}/" }}
                local _, no = ed:http{{ url = "https://elsewhere.example/" }}
                local _, bad = ed:http{{ url = "http://elsewhere.example/" }}
                ed:notify(r.status .. "|" .. r.headers.location .. "|" .. no .. "|" .. bad)
            end)
        end)"#
    );
    let (_dir, mut ed, mut plugins) = http_session(&script, "\"net:127.0.0.1\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    let m = ed.message().to_owned();
    assert!(
        m.starts_with(
            "302|https://elsewhere.example/|plugin p may not make requests to elsewhere.example"
        ),
        "{m}"
    );
    assert!(
        m.ends_with("|http: elsewhere.example needs https (http only for this machine)"),
        "{m}"
    );
}

#[test]
fn http_arguments_are_checked_at_once() {
    let script = r#"local ed = ...
        ed:command("go", "", function(ed)
            ed:task(function(ed)
                local out = {}
                for _, req in {
                    { url = "https://h/", method = "GET X" },
                    { url = "https://h/", headers = { ["Bad Name"] = "v" } },
                    { url = "https://h/", headers = { A = "line\r\nInjected: 1" } },
                    { url = "https://h/", body = "a\0b" },
                } do
                    local ok, e = pcall(ed.http, ed, req)
                    table.insert(out, tostring(e):match("http: [^\n]*") or tostring(e))
                end
                ed:notify(table.concat(out, ";"))
            end)
        end)"#;
    let (_dir, mut ed, mut plugins) = http_session(script, "\"net:h\"");
    ed.run_named("go", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        ed.message(),
        "http: not a method: \"GET X\";http: not a header name: \"Bad Name\";http: header A: one line of at most 16 KiB;http: the body holds a NUL byte"
    );
}

// ---- Stage 13d-1 T3: file watching ----

type WatchRx = std::sync::mpsc::Receiver<(Owner, u64, Vec<flash_core::fsjob::WatchEvent>)>;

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

// ---- Stage 13d-1 T5: Noctalia ----

const PALETTE: &str = r##"-- Generated by Noctalia.
return {
  bg = "#0e1416", fg = "#dee3e5", muted = "#bfc8ca", outline = "#899295",
  border = "#3f484a", surface = "#1b2122", low = "#171d1e", high = "#252b2c",
  primary = "#83d3e3", on_primary = "#00363e", primary_container = "#004e59",
  on_primary_container = "#a1efff", secondary = "#b1cbd1", on_secondary = "#1c3439",
  tertiary = "#bcc5eb", on_tertiary = "#262f4d", error = "#ffb4ab", on_error = "#690005",
  green = "#83d3e3", yellow = "#b1cbd1", blue = "#bcc5eb", magenta = "#91cef5", cyan = "#b4ccbc",
}
"##;

fn noctalia_session(
    with_watcher: bool,
) -> (tempfile::TempDir, PathBuf, Editor, Plugins, Option<WatchRx>) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(t.join("pal")).unwrap();
    fs::write(t.join("pal/palette.lua"), PALETTE).unwrap();
    let pkg =
        fs::canonicalize(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../plugins/noctalia"))
            .unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.noctalia]\npath = \"{}\"\nallow = [\"fs.read:{}\"]\n",
            pkg.display(),
            t.join("pal").display()
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    let rx = with_watcher.then(|| {
        let (tx, rx) = std::sync::mpsc::channel();
        plugins.set_watcher(
            crate::watch::Watcher::spawn(move |o, id, events| tx.send((o, id, events)).is_ok())
                .unwrap(),
        );
        rx
    });
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        Scope::Global,
        "noctalia-palette",
        &t.join("pal/palette.lua").display().to_string(),
    )
    .unwrap();
    ed.run_named("noctalia-reload", &Context::default());
    pump(&mut ed, &mut plugins);
    (dir, t, ed, plugins, rx)
}

fn text_colors(ed: &Editor) -> (flash_core::theme::Color, flash_core::theme::Color) {
    let s = ed.theme().ui().text;
    (s.fg, s.bg)
}

#[test]
fn noctalia_applies_the_palette() {
    use flash_core::theme::{Attributes, Color};
    let (_d, _t, ed, _p, _rx) = noctalia_session(false);
    let style = |scope| ed.theme().get(scope).unwrap();
    assert_eq!(
        text_colors(&ed),
        (Color::Rgb(0xde, 0xe3, 0xe5), Color::Reset)
    );
    assert_eq!(style("ui.prompt").bg, Color::Reset);
    let selection = style("ui.selection.primary");
    assert_eq!(selection.fg, Color::Rgb(0xa1, 0xef, 0xff));
    assert_eq!(selection.bg, Color::Rgb(0x00, 0x4e, 0x59));
    assert_eq!(style("ui.selection").bg, Color::Rgb(0x2f, 0x35, 0x36));
    assert_eq!(style("ui.popup.selected").bg, selection.bg);
    assert_eq!(style("ui.popup").bg, Color::Rgb(0x1b, 0x21, 0x22));
    let ui = ed.theme().ui();
    assert_eq!(ui.linenr.bg, ui.text.bg);
    assert_eq!(ui.linenr.fg, Color::Rgb(0x89, 0x92, 0x95));
    assert_eq!(ui.linenr_selected.bg, ui.text.bg);
    assert_eq!(ui.linenr_selected.fg, Color::Rgb(0x83, 0xd3, 0xe3));
    assert_eq!(style("syntax.comment").fg, Color::Rgb(0x89, 0x92, 0x95));
    let keyword = style("syntax.keyword");
    assert_eq!(keyword.fg, Color::Rgb(0x83, 0xd3, 0xe3));
    assert!(keyword.attributes.contains(Attributes::BOLD));
    assert_eq!(style("syntax.function").fg, Color::Rgb(0xbc, 0xc5, 0xeb));
    assert_eq!(style("syntax.constant").fg, Color::Rgb(0xb1, 0xcb, 0xd1));
}

#[test]
fn noctalia_keeps_the_last_good_colors_on_a_partial_write() {
    let (_d, t, mut ed, mut plugins, _rx) = noctalia_session(false);
    let good = text_colors(&ed);
    fs::write(t.join("pal/palette.lua"), "return {\n  bg = \"#000000\",\n").unwrap();
    ed.run_named("noctalia-reload", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(text_colors(&ed), good);
    assert_eq!(ed.message(), "noctalia: the palette has no fg");
}

#[test]
fn noctalia_reapplies_after_the_palette_changes() {
    use flash_core::theme::Color;
    let (_d, t, mut ed, mut plugins, rx) = noctalia_session(true);
    let rx = rx.unwrap();
    let new = PALETTE.replace("#dee3e5", "#feefea");
    // Writes until the watch (added on its thread) sees one.
    let mut got = None;
    for _ in 0..50 {
        fs::write(t.join("pal/palette.lua"), &new).unwrap();
        if let Ok(batch) = rx.recv_timeout(Duration::from_millis(100)) {
            got = Some(batch);
            break;
        }
    }
    let (o, id, events) = got.expect("a watch event");
    plugins.watch_event(o, id, events);
    pump(&mut ed, &mut plugins);
    assert_eq!(
        text_colors(&ed).0,
        Color::Rgb(0xde, 0xe3, 0xe5),
        "not before 150 ms"
    );
    let later = ed.now().saturating_add(Duration::from_millis(200));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(
        text_colors(&ed),
        (Color::Rgb(0xfe, 0xef, 0xea), Color::Reset)
    );
}

// ---- Stage 13d-2 T7: ed:terminal ----

/// A session whose plugin `p` (granted `allow`, plus reads of its
/// directory) runs `source`, with a real terminal host; and its channel.
fn terminal_session(
    source: &str,
    allow: &str,
) -> (
    tempfile::TempDir,
    Editor,
    Plugins,
    std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let plugin = t.join("p.luau");
    fs::write(&plugin, source).unwrap();
    let mut ed = editor();
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.p]\npath = \"{}\"\nallow = [{allow}\"fs.read:{}\"]\n",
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
    plugins.set_terminals(crate::terminals::Terminals::new(move |m| {
        tx.send(m).is_ok()
    }));
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: plugin });
    (dir, ed, plugins, rx)
}

/// Pumps plugin work and terminal messages until `done` holds (or 5 s).
fn term_until(
    ed: &mut Editor,
    plugins: &mut Plugins,
    rx: &std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
    done: impl Fn(&Editor) -> bool,
) {
    let start = std::time::Instant::now();
    loop {
        pump(ed, plugins);
        plugins.refresh_terminals(ed);
        if done(ed) {
            return;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "{}; focused terminal:\n{}",
            ed.message(),
            focused_terminal(ed)
        );
        if let Ok(crate::terminals::TermMsg::Exit(doc, code)) =
            rx.recv_timeout(Duration::from_millis(20))
        {
            plugins.terminal_exit(ed, doc, code);
        }
    }
}

/// The text of the terminal shown in the focused pane.
fn focused_terminal(ed: &Editor) -> String {
    let Some(doc) = ed.focus().and_then(|v| ed.view(v)).map(|v| v.doc()) else {
        return String::new();
    };
    ed.terminal_screen(doc).map_or_else(String::new, |s| {
        (0..s.rows).map(|y| s.row_text(y) + "\n").collect()
    })
}

const TERMINAL_PLUGIN: &str = r#"local ed = ...
    ed:command("go", "", function(ed)
        T = ed:terminal({
            cmd = { "sh" },
            env = { PS1 = "$ " },
            on_exit = function(ed, code) ed:notify("exit " .. tostring(code)) end,
        })
        P = ed:panel({ kind = "dock", panes = { { buffer = T } } })
        ed:terminal_enter(ed:panel_pane(P, 1))
    end)
    ed:command("send", "", function(ed) ed:terminal_send(T, "echo sent\r") end)
    ed:command("kill", "", function(ed) ed:terminal_kill(T) end)
    ed:command("steal", "", function(ed)
        local b = ed:buffer({ name = "x" })
        local ok, e = pcall(ed.terminal_send, ed, b, "x")
        ed:notify(tostring(e):match("not a terminal of this plugin's") or tostring(e))
    end)"#;

#[test]
fn terminal_needs_run_grant() {
    let (_d, mut ed, mut plugins, rx) = terminal_session(TERMINAL_PLUGIN, "");
    ed.run_named("go", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().starts_with("exit")
    });
    assert_eq!(ed.message(), "exit nil");
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    assert_eq!(ed.terminal_screen(doc).unwrap().exited, Some(None));
}

#[test]
fn keys_and_sends_reach_the_program_and_exit_calls_on_exit() {
    let (_d, mut ed, mut plugins, rx) = terminal_session(TERMINAL_PLUGIN, "\"run:sh\", ");
    ed.run_named("go", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).starts_with('$')
    });
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // Typed keys go to the shell.
    keys(&mut ed, &mut plugins, "e c h o space t y p e d ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).lines().any(|l| l == "typed")
    });
    ed.run_named("send", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).lines().any(|l| l == "sent")
    });
    ed.run_named("steal", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.message(), "not a terminal of this plugin's");
    keys(&mut ed, &mut plugins, "e x i t space 5 ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().starts_with("exit")
    });
    assert_eq!(ed.message(), "exit 5");
}

#[test]
fn terminal_kill_ends_the_program_and_keeps_the_buffer() {
    let (_d, mut ed, mut plugins, rx) = terminal_session(TERMINAL_PLUGIN, "\"run:sh\", ");
    ed.run_named("go", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).starts_with('$')
    });
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    ed.run_named("kill", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        ed.message().starts_with("exit")
    });
    assert!(ed.terminal_screen(doc).unwrap().exited.is_some());
    assert!(ed.document(doc).is_some(), "the buffer stays");
}

#[test]
fn unload_kills_terminal() {
    let (_d, mut ed, mut plugins, rx) = terminal_session(TERMINAL_PLUGIN, "\"run:sh\", ");
    ed.run_named("go", &Context::default());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).starts_with('$')
    });
    let owner = plugins.host().unwrap().owner("p").unwrap();
    assert_eq!(plugins.terminals().unwrap().running(owner), 1);
    plugins.serve(
        &mut ed,
        Owner::BUILTIN,
        PluginOp::Unload { name: "p".into() },
    );
    // Its buffer closed with it, and its program goes.
    let start = std::time::Instant::now();
    while plugins.terminals().unwrap().running(owner) > 0 {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "unload kills its terminal"
        );
        if let Ok(crate::terminals::TermMsg::Exit(doc, code)) =
            rx.recv_timeout(Duration::from_millis(20))
        {
            plugins.terminal_exit(&mut ed, doc, code);
        }
    }
}

// ---- Stage 13d-2 T8: the bundled terminal plugin ----

/// The bundled plugins started in a temporary start directory, with real
/// terminals, `sh` as the shell, and `lazygit` a stub script there: it
/// says so, echoes `esc` as `got-esc`, and exits on `q`.
fn terminal_plugin_session() -> (
    tempfile::TempDir,
    Editor,
    Plugins,
    std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let stub = t.join("lazygit");
    fs::write(
        &stub,
        "#!/bin/sh\nstty -icanon -echo min 1\necho lazygit-stub\nesc=$(printf '\\033')\n\
         while :; do c=$(dd bs=1 count=1 2>/dev/null)\n\
         case \"$c\" in q) exit 0;; \"$esc\") echo got-esc;; esac; done\n",
    )
    .unwrap();
    fs::set_permissions(&stub, fs::Permissions::from_mode(0o755)).unwrap();
    let mut ed = Editor::new(100, 30);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.set_shell("sh");
    plugins.which.insert("lazygit".into(), Some(stub));
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_terminals(crate::terminals::Terminals::new(move |m| {
        tx.send(m).is_ok()
    }));
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (dir, ed, plugins, rx)
}

/// The panels open, by title.
fn panel_titles(ed: &Editor) -> Vec<String> {
    ed.panels().map(|p| p.title.to_string()).collect()
}

#[test]
fn ctrl_slash_toggles_shell_dock_and_the_same_shell_comes_back() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    keys(&mut ed, &mut plugins, "C-/");
    assert_eq!(panel_titles(&ed), ["terminal"], "{}", ed.message());
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    keys(&mut ed, &mut plugins, "x = 4 2 ret e c h o space $ x ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).lines().any(|l| l == "42")
    });
    let shell = ed.view(ed.focus().unwrap()).unwrap().doc();
    // C-_ (what many terminals send for C-/) hides it, from terminal mode.
    keys(&mut ed, &mut plugins, "C-_");
    assert!(panel_titles(&ed).is_empty());
    assert_ne!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // The same shell, its variable still set.
    keys(&mut ed, &mut plugins, "C-/");
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc(), shell);
    keys(&mut ed, &mut plugins, "e c h o space $ x $ x ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).lines().any(|l| l == "4242")
    });
    // `esc esc` leaves terminal mode; `i` goes back in.
    keys(&mut ed, &mut plugins, "esc esc");
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    keys(&mut ed, &mut plugins, "i");
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
}

#[test]
fn shell_exit_closes_dock() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    keys(&mut ed, &mut plugins, "C-/");
    let shell = ed.view(ed.focus().unwrap()).unwrap().doc();
    keys(&mut ed, &mut plugins, "e x i t ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| panel_titles(ed).is_empty());
    assert!(ed.document(shell).is_none(), "its buffer goes");
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // A new shell next time.
    keys(&mut ed, &mut plugins, "C-/");
    assert_eq!(panel_titles(&ed), ["terminal"]);
    assert_ne!(ed.view(ed.focus().unwrap()).unwrap().doc(), shell);
}

#[test]
fn space_g_opens_lazygit_float_whose_esc_goes_at_once_and_q_closes_it() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    keys(&mut ed, &mut plugins, "space G");
    assert_eq!(panel_titles(&ed), ["lazygit"], "{}", ed.message());
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).contains("lazygit-stub")
    });
    // No timeout passes: `esc` is sent as it is pressed.
    keys(&mut ed, &mut plugins, "esc");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        focused_terminal(ed).contains("got-esc")
    });
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    keys(&mut ed, &mut plugins, "q");
    term_until(&mut ed, &mut plugins, &rx, |ed| panel_titles(ed).is_empty());
}

// ---- DECISIONS 174: terminal panes and tabs in zellij's keys ----

/// The document the focused view shows.
fn focused_doc(ed: &Editor) -> flash_core::DocumentId {
    ed.view(ed.focus().unwrap()).unwrap().doc()
}

/// Pumps terminal messages until the shell in the focused pane printed
/// `line` as a line of its own.
fn shell_printed(
    ed: &mut Editor,
    plugins: &mut Plugins,
    rx: &std::sync::mpsc::Receiver<crate::terminals::TermMsg>,
    line: &str,
) {
    term_until(ed, plugins, rx, |ed| {
        focused_terminal(ed).lines().any(|l| l.trim_end() == line)
    });
}

#[test]
fn alt_t_n_opens_a_shell_tab_that_the_buffer_list_and_tab_keys_come_back_to() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    let file = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-t n");
    assert_eq!(
        ed.tiles().len(),
        1,
        "a tab takes the tile: {}",
        ed.message()
    );
    let tab = focused_doc(&ed);
    assert!(ed.is_terminal(tab));
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    keys(&mut ed, &mut plugins, "x = 4 2 ret e c h o space $ x ret");
    shell_printed(&mut ed, &mut plugins, &rx, "42");
    // C-\ leaves the terminal mode: keys act on the editor again.
    keys(&mut ed, &mut plugins, "C-\\");
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // The previous buffer in the tile: the file, in its own view.
    keys(&mut ed, &mut plugins, "A-t h");
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(focused_doc(&ed), file);
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // Back to the tab: the same shell, taking keys at once.
    keys(&mut ed, &mut plugins, "A-t l");
    assert_eq!(focused_doc(&ed), tab);
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    keys(&mut ed, &mut plugins, "e c h o space $ x $ x ret");
    shell_printed(&mut ed, &mut plugins, &rx, "4242");
    // The buffer picker lists it by name.
    keys(&mut ed, &mut plugins, "C-\\ space b");
    let picker = ed.picker().expect("the buffer picker");
    let names: Vec<String> = (0..picker.total())
        .filter_map(|i| picker.item(i).map(|it| it.label.clone()))
        .collect();
    assert!(names.iter().any(|n| n == "terminal 1"), "{names:?}");
    keys(&mut ed, &mut plugins, "esc");
}

#[test]
fn alt_p_n_opens_a_shell_pane_beside_and_alt_keys_move_between_panes() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    // The Ctrl prefixes are not the multiplexer's (owner: Alt).
    keys(&mut ed, &mut plugins, "C-p n C-t n");
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.focus(), Some(file_view));
    // 100 × 29: wider than twice its height, so beside.
    keys(&mut ed, &mut plugins, "A-p n");
    assert_eq!(ed.tiles().len(), 2, "{}", ed.message());
    let pane = ed.focus().unwrap();
    assert_ne!(pane, file_view);
    let (f, p) = (ed.tiles()[0].1, ed.tiles()[1].1);
    assert!(p.x > f.x && p.y == f.y, "beside: {f:?} {p:?}");
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    keys(&mut ed, &mut plugins, "e c h o space p a n e ret");
    shell_printed(&mut ed, &mut plugins, &rx, "pane");
    // A-h from the terminal: to the file, in normal mode.
    keys(&mut ed, &mut plugins, "A-h");
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // A-l back: the pane takes keys again.
    keys(&mut ed, &mut plugins, "A-l");
    assert_eq!(ed.focus(), Some(pane));
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // A-p h / A-p l do the same.
    keys(&mut ed, &mut plugins, "A-p h");
    assert_eq!(ed.focus(), Some(file_view));
    keys(&mut ed, &mut plugins, "A-p l");
    assert_eq!(ed.focus(), Some(pane));
    // Another pane, from the terminal with A-n: about 50 × 29, so below.
    keys(&mut ed, &mut plugins, "A-n");
    assert_eq!(ed.tiles().len(), 3, "{}", ed.message());
    let below = ed.focus().unwrap();
    let r = ed.tiles().iter().find(|(v, _)| *v == pane).unwrap().1;
    let b = ed.tiles().iter().find(|(v, _)| *v == below).unwrap().1;
    assert!(b.y > r.y && b.x == r.x, "below: {r:?} {b:?}");
    let owner = plugins.host().unwrap().owner("terminal").unwrap();
    assert_eq!(plugins.terminals().unwrap().running(owner), 2);
    // A-p x closes the focused pane, and its shell ends.
    let below_doc = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-p x");
    assert_eq!(ed.tiles().len(), 2);
    assert!(ed.document(below_doc).is_none());
    term_until(&mut ed, &mut plugins, &rx, |_| true);
    let start = std::time::Instant::now();
    while plugins.terminals().unwrap().running(owner) > 1 {
        assert!(start.elapsed() < Duration::from_secs(5), "the shell ends");
        if let Ok(crate::terminals::TermMsg::Exit(doc, code)) =
            rx.recv_timeout(Duration::from_millis(20))
        {
            plugins.terminal_exit(&mut ed, doc, code);
        }
    }
}

#[test]
fn a_tab_whose_shell_exits_gives_the_tile_back_and_alt_t_x_closes_one() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    keys(&mut ed, &mut plugins, "A-t n");
    let first = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "e x i t ret");
    term_until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(first).is_none()
    });
    assert_eq!(ed.focus(), Some(file_view), "the file is shown again");
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // A-t x ends a tab from the terminal mode.
    keys(&mut ed, &mut plugins, "A-t n");
    let second = focused_doc(&ed);
    assert_ne!(second, first);
    keys(&mut ed, &mut plugins, "A-t x");
    assert!(ed.document(second).is_none());
    assert_eq!(ed.focus(), Some(file_view));
    // A-t x on a tab in a split keeps the split: the tile shows the
    // previous buffer, as closing a tab (not a pane) should.
    keys(&mut ed, &mut plugins, "A-p r");
    assert_eq!(ed.tiles().len(), 2);
    let pane_shell = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-t n");
    let third = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-t x");
    assert!(ed.document(third).is_none());
    assert_eq!(ed.tiles().len(), 2, "the tile stays");
    assert_eq!(focused_doc(&ed), pane_shell, "showing the previous buffer");
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // A-p x closes the pane itself.
    keys(&mut ed, &mut plugins, "A-p x");
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.focus(), Some(file_view));
    // The name is free again: the next tab is "terminal 1".
    keys(&mut ed, &mut plugins, "A-t n");
    assert_eq!(
        ed.document(focused_doc(&ed)).unwrap().name(),
        Some("terminal 1")
    );
}

#[test]
fn the_dock_still_toggles_and_c_backslash_leaves_it() {
    let (_d, mut ed, mut plugins, _rx) = terminal_plugin_session();
    keys(&mut ed, &mut plugins, "C-/");
    assert_eq!(panel_titles(&ed), ["terminal"]);
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    keys(&mut ed, &mut plugins, "C-\\");
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    // A-p x on the dock closes it and its shell.
    keys(&mut ed, &mut plugins, "A-p x");
    assert!(panel_titles(&ed).is_empty());
}

#[test]
fn alt_keys_work_with_alt_held_or_typed_slowly_and_ctrl_hjkl_move_between_panes() {
    let (_d, mut ed, mut plugins, _rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    // Alt held for the second key too.
    keys(&mut ed, &mut plugins, "A-p A-r");
    assert_eq!(ed.tiles().len(), 2, "{}", ed.message());
    let right = ed.focus().unwrap();
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // C-h / C-l, from the terminal and from normal mode.
    keys(&mut ed, &mut plugins, "C-h");
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(ed.input_mode(), flash_core::ModeId::NORMAL);
    keys(&mut ed, &mut plugins, "C-l");
    assert_eq!(ed.focus(), Some(right));
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // A pane below the right one: C-k up to it, C-j down again.
    keys(&mut ed, &mut plugins, "A-p A-d");
    assert_eq!(ed.tiles().len(), 3, "{}", ed.message());
    let below = ed.focus().unwrap();
    keys(&mut ed, &mut plugins, "C-k");
    assert_eq!(ed.focus(), Some(right));
    keys(&mut ed, &mut plugins, "C-j");
    assert_eq!(ed.focus(), Some(below));
    keys(&mut ed, &mut plugins, "A-p A-x");
    assert_eq!(ed.tiles().len(), 2);
    // Tabs with Alt held: new, previous, next, close.
    keys(&mut ed, &mut plugins, "A-t A-n");
    let tab = focused_doc(&ed);
    assert_eq!(ed.tiles().len(), 2, "a tab takes the tile");
    keys(&mut ed, &mut plugins, "A-t A-h");
    assert_ne!(focused_doc(&ed), tab);
    keys(&mut ed, &mut plugins, "A-t A-l");
    assert_eq!(focused_doc(&ed), tab);
    keys(&mut ed, &mut plugins, "A-t A-x");
    assert!(ed.document(tab).is_none());
    assert_eq!(ed.tiles().len(), 2, "the tile stays");
    // From a terminal, a person's pause between `A-p` and `x` (600 ms,
    // over the lone `esc`'s 200) still closes the pane.
    keys(&mut ed, &mut plugins, "C-l");
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    let t0 = ed.now();
    let later = flash_core::Timestamp::from_nanos(t0.as_nanos() + 600_000_000);
    ed.handle_at(
        &flash_core::Event::Key(flash_core::parse_key("A-p").unwrap()),
        t0,
    );
    pump(&mut ed, &mut plugins);
    ed.tick_at(later);
    ed.handle_at(
        &flash_core::Event::Key(flash_core::parse_key("x").unwrap()),
        later,
    );
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.tiles().len(), 1, "{}", ed.message());
    assert_eq!(ed.focus(), Some(file_view));
}

#[test]
fn alt_t_x_on_the_only_buffer_closes_like_a_pane_and_never_leaves_no_view() {
    // Review of DECISIONS 174: with nothing else for the tile to show,
    // the tab's buffer was closed under its last view, leaving no view
    // at all (and no quit).
    let (_d, mut ed, mut plugins, _rx) = terminal_plugin_session();
    let file = focused_doc(&ed);
    keys(&mut ed, &mut plugins, "A-p r");
    let shell = focused_doc(&ed);
    ed.close_document(file).unwrap();
    assert_eq!(ed.documents().count(), 1, "only the shell is left");
    ed.run_named("terminal-tab-close", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(ed.document(shell).is_none(), "{}", ed.message());
    // As `A-p x` (and `C-w q`) on the last view: Flash quits.
    assert!(ed.should_quit(), "{}", ed.message());
}

#[test]
fn the_alt_keys_work_from_insert_mode_in_a_file() {
    let (_d, mut ed, mut plugins, _rx) = terminal_plugin_session();
    let file_view = ed.focus().unwrap();
    keys(&mut ed, &mut plugins, "i");
    assert_eq!(ed.input_mode(), flash_core::ModeId::INSERT);
    keys(&mut ed, &mut plugins, "A-p r");
    assert_eq!(ed.tiles().len(), 2, "{}", ed.message());
    assert_eq!(ed.input_mode(), flash_core::ModeId::TERMINAL);
    // Back to the file: it is still in insert mode, and typing edits it.
    keys(&mut ed, &mut plugins, "A-h");
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(ed.input_mode(), flash_core::ModeId::INSERT);
    keys(&mut ed, &mut plugins, "z");
    let text = ed.document(focused_doc(&ed)).unwrap().text().to_string();
    assert!(text.starts_with('z'), "{text}");
    // A tab from insert mode, held Alt.
    keys(&mut ed, &mut plugins, "A-t A-n");
    assert!(ed.is_terminal(focused_doc(&ed)));
    assert_eq!(ed.tiles().len(), 2);
}

/// Threads of this process (Linux): printed by the leak test below, for
/// a run of it alone (`--test-threads=1`); other tests' threads make it
/// no assertion.
fn thread_count() -> usize {
    fs::read_dir("/proc/self/task").map_or(0, |d| d.count())
}

#[test]
fn opening_and_closing_many_panes_and_tabs_leaves_nothing_behind() {
    let (_d, mut ed, mut plugins, rx) = terminal_plugin_session();
    // Load the plugin (and its hook) first: the baseline includes it.
    keys(&mut ed, &mut plugins, "A-t n A-t x");
    let owner = plugins.host().unwrap().owner("terminal").unwrap();
    let drain = |ed: &mut Editor, plugins: &mut Plugins| {
        let start = std::time::Instant::now();
        while plugins.terminals().unwrap().running(owner) > 0 {
            assert!(
                start.elapsed() < Duration::from_secs(10),
                "every shell ends"
            );
            if let Ok(crate::terminals::TermMsg::Exit(doc, code)) =
                rx.recv_timeout(Duration::from_millis(20))
            {
                plugins.terminal_exit(ed, doc, code);
            }
            pump(ed, plugins);
        }
        // Exits reported after the last one was seen: none are left.
        while let Ok(m) = rx.recv_timeout(Duration::from_millis(50)) {
            if let crate::terminals::TermMsg::Exit(doc, code) = m {
                plugins.terminal_exit(ed, doc, code);
            }
        }
        pump(ed, plugins);
    };
    drain(&mut ed, &mut plugins);
    let views = ed.views().count();
    let docs = ed.documents().count();
    plugins.host().unwrap().collect();
    let heap = plugins.host().unwrap().used_memory();
    let threads = thread_count();
    for _ in 0..25 {
        // A tab closed with A-t x, a pane with A-p x, a pane whose shell
        // exits, and a tab left by A-t h then closed from the buffer.
        keys(&mut ed, &mut plugins, "A-t n A-t x A-p n A-p x A-p r");
        keys(&mut ed, &mut plugins, "e x i t ret");
        keys(&mut ed, &mut plugins, "A-t n C-\\ A-t h A-t l A-t x");
        drain(&mut ed, &mut plugins);
    }
    assert_eq!(plugins.terminals().unwrap().running(owner), 0);
    assert_eq!(ed.views().count(), views, "no view is left behind");
    assert_eq!(ed.documents().count(), docs, "no buffer is left behind");
    assert!(ed.terminal_sizes().is_empty());
    assert_eq!(ed.tiles().len(), 1);
    plugins.host().unwrap().collect();
    let grown = plugins.host().unwrap().used_memory().saturating_sub(heap);
    assert!(grown < 64 * 1024, "the plugin VM grew {grown} bytes");
    // Reader threads end with their programs; kill threads after 1 s.
    std::thread::sleep(crate::terminals::KILL_GRACE + Duration::from_millis(200));
    eprintln!("threads: {threads} before, {} after", thread_count());
}

// ---- Stage 13e T1: ed:language and the format plugin ----

/// Writes an executable `sh` script `name` into `dir`.
fn stub(dir: &Path, name: &str, body: &str) -> PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let p = dir.join(name);
    fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
    p
}

/// The bundled plugins started in a temporary directory showing
/// `<dir>/<file>` (holding `text`), with the languages known and
/// `config` applied; `stubs` are formatter programs, by name.
fn format_session(
    file: &str,
    text: &str,
    config: Option<&str>,
    stubs: &[(&str, &str)],
) -> (tempfile::TempDir, PathBuf, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    // Not on disk yet: the first save makes it (a file there already
    // would be a conflict for a buffer not loaded from it).
    let path = t.join(file);
    let mut ed = Editor::new(100, 30);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", config);
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from(text), Some(path.clone()));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    fs::create_dir(t.join("bin")).unwrap();
    for (name, body) in stubs {
        let p = stub(&t.join("bin"), name, body);
        plugins.which.insert((*name).into(), Some(p));
    }
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (dir, path, ed, plugins)
}

/// The focused buffer's text.
fn buffer_text(ed: &Editor) -> String {
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    ed.document(doc).unwrap().text().to_string()
}

fn toast_texts(ed: &Editor) -> Vec<String> {
    ed.toasts().iter().map(|t| t.text.to_string()).collect()
}

const UPPER: &str = "tr a-z A-Z";

#[test]
fn language_of_a_view() {
    let (_d, path, mut ed, mut plugins) = format_session("a.rs", "fn a() {}\n", None, &[]);
    let p = path.with_file_name("p.luau");
    fs::write(
        &p,
        r#"local ed = ...
        ed:command("lang", "", function(ed) ed:notify(tostring(ed:language(ed:focus()))) end)"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: p });
    ed.run_named("lang", &Context::default());
    assert_eq!(ed.message(), "rust");
}

#[test]
fn format_replaces_text_as_one_undo_step() {
    let (_d, _p, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\nfn b() {}\n",
        None,
        &[("rustfmt", UPPER)],
    );
    keys(&mut ed, &mut plugins, "j l l");
    let v = ed.focus().unwrap();
    let before = *ed.selection(v).unwrap().primary();
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "FN A() {}\nFN B() {}\n",
        "{}",
        ed.message()
    );
    // The cursor kept its line and column.
    assert_eq!(*ed.selection(v).unwrap().primary(), before);
    ed.run_named("undo", &Context::default());
    assert_eq!(buffer_text(&ed), "fn a() {}\nfn b() {}\n");
}

/// A clang-format stub: logs each call's arguments to `bin/args` and, for
/// `--dump-config`, prints whether formatting is off: always with a
/// project file that turns it off (`project = "off"`), never with one
/// that formats (`"on"`), and only with the `none` fallback without one
/// (`""`). Else it echoes its input.
fn clang_stub(project: &str) -> String {
    format!(
        r#"echo "$@" >> "$(dirname "$0")/args"
case "$*" in
  *--dump-config*)
    case "{project}:$*" in
      off:*|:*fallback-style=none*) echo "DisableFormat:   true" ;;
      *) echo "DisableFormat:   false" ;;
    esac ;;
  *) cat ;;
esac"#
    )
}

#[test]
fn clang_format_is_told_the_editors_indent() {
    // DECISIONS 165: with no .clang-format, the style is the indent the
    // editor types in this buffer (detected: two spaces here; tab-width 4
    // for a file with no indent yet), in --style (clang-format 23 refuses
    // a style that is not a name in --fallback-style).
    for (text, width) in [("int main() {\n  return 0;\n}\n", 2), ("int x;\n", 4)] {
        let (_d, path, mut ed, mut plugins) =
            format_session("a.cpp", text, None, &[("clang-format", &clang_stub(""))]);
        ed.run_named("format", &Context::default());
        pump(&mut ed, &mut plugins);
        let args = fs::read_to_string(path.with_file_name("bin").join("args")).unwrap();
        let last = args.lines().last().unwrap();
        assert_eq!(
            last,
            format!(
                "--assume-filename={} --style={{BasedOnStyle: LLVM, IndentWidth: {width}, TabWidth: {width}, UseTab: Never}}",
                path.display()
            ),
            "{args}"
        );
        assert_eq!(buffer_text(&ed), text, "{}", ed.message());
    }
}

#[test]
fn a_projects_clang_format_file_wins() {
    // A file that formats, or one that turns formatting off: --style=file.
    for project in ["on", "off"] {
        let (_d, path, mut ed, mut plugins) = format_session(
            "a.cpp",
            "int x;\n",
            None,
            &[("clang-format", &clang_stub(project))],
        );
        ed.run_named("format", &Context::default());
        pump(&mut ed, &mut plugins);
        let args = fs::read_to_string(path.with_file_name("bin").join("args")).unwrap();
        assert_eq!(
            args.lines().last().unwrap(),
            format!("--assume-filename={} --style=file", path.display()),
            "{project}: {args}"
        );
    }
}

/// Owner, 2026-11-30: formatting Python said `ruff: unexpected argument
/// '--force-exit-zero'` (a flag ruff never had; `--exit-zero` is meant).
/// The real ruff, when installed: imports sorted, then formatted.
#[test]
fn format_python_with_the_real_ruff() {
    let Some(ruff) = crate::procs::find_on_path("ruff") else {
        eprintln!("skipped: no ruff");
        return;
    };
    let (_d, _p, mut ed, mut plugins) = format_session(
        "a.py",
        "import sys\nimport os\nprint( os,sys )\n",
        None,
        &[],
    );
    plugins.which.insert("ruff".into(), Some(ruff));
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "import os\nimport sys\n\nprint(os, sys)\n",
        "{}",
        ed.message()
    );
}

#[test]
fn format_on_save_formats_then_saves() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.rs", "fn a() {}\n", None, &[("rustfmt", UPPER)]);
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "FN A() {}\n",
        "{}",
        ed.message()
    );
    assert!(
        !ed.document(ed.view(ed.focus().unwrap()).unwrap().doc())
            .unwrap()
            .is_modified()
    );
}

/// Owner, follow-up to the notebook plugin: `:w` on a notebook in the
/// cell view ran ruff with the `.ipynb` name on the cells, and ruff,
/// expecting notebook JSON, failed. A buffer whose saves another plugin
/// writes is neither formatted on save nor by `format`; the save writes
/// that plugin's form.
#[test]
fn format_leaves_a_buffer_whose_saves_a_plugin_writes() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.rs", "fn a() {}\n", None, &[("rustfmt", UPPER)]);
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    let owner = ed.new_owner("notebook").unwrap();
    ed.claim_saves(doc, owner, |_, _| Ok("the file's form\n".to_owned()))
        .unwrap();
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        "the file's form\n",
        "{}",
        ed.message()
    );
    assert_eq!(buffer_text(&ed), "fn a() {}\n", "not formatted");
    assert_eq!(toast_texts(&ed), Vec::<String>::new());

    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(buffer_text(&ed), "fn a() {}\n");
    assert_eq!(
        ed.message(),
        "format: a plugin writes this buffer's saves in another form; not formatted"
    );

    // Released, the buffer formats on save again.
    ed.release_saves(doc, owner);
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "FN A() {}\n");
}

#[test]
fn format_failure_still_saves() {
    let (_d, path, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\n",
        None,
        &[("rustfmt", "echo 'error: boom' >&2; exit 1")],
    );
    keys(&mut ed, &mut plugins, "i x esc");
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "xfn a() {}\n");
    assert_eq!(toast_texts(&ed), ["format: rustfmt: error: boom"]);
}

#[test]
fn format_stale_saves_current_text() {
    let (_d, path, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\n",
        None,
        &[("rustfmt", "sleep 0.3; tr a-z A-Z")],
    );
    // Programs on their threads, so the edit lands while it runs.
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_procs(crate::procs::Procs::new(move |d| tx.send(d).is_ok()));
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    keys(&mut ed, &mut plugins, "i x esc");
    let done = rx.recv_timeout(Duration::from_secs(5)).unwrap();
    plugins.deliver(done.owner, done.ticket, done.answer);
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "xfn a() {}\n");
    assert_eq!(
        toast_texts(&ed),
        ["format: the buffer changed while formatting; not formatted"]
    );
}

#[test]
fn format_then_wq_quits() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.rs", "fn a() {}\n", None, &[("rustfmt", UPPER)]);
    keys(&mut ed, &mut plugins, ": w q ret");
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "FN A() {}\n");
    assert!(ed.should_quit(), "{}", ed.message());
}

#[test]
fn format_toggle_and_json_skip() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.json", "{\"a\": 1}\n", None, &[("biome", UPPER)]);
    // JSON is saved as it is by default.
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"a\": 1}\n");
    // `space l f` still formats it.
    keys(&mut ed, &mut plugins, "space l f");
    assert_eq!(buffer_text(&ed), "{\"A\": 1}\n", "{}", ed.message());
    keys(&mut ed, &mut plugins, "u");
    ed.set_option_text(Scope::Global, "format-json-on-save", "true")
        .unwrap();
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{\"A\": 1}\n");
    // Off: saved as it is.
    keys(&mut ed, &mut plugins, "space u f");
    assert_eq!(ed.message(), "format on save off");
    keys(&mut ed, &mut plugins, "i x esc");
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "x{\"A\": 1}\n");
}

#[test]
fn format_without_grant_says_so() {
    let (_d, _p, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\n",
        Some("[plugins.format]\nallow = []\n"),
        &[("rustfmt", UPPER)],
    );
    keys(&mut ed, &mut plugins, "space l f");
    assert!(
        ed.message().contains("may not run rustfmt"),
        "{}",
        ed.message()
    );
    assert_eq!(buffer_text(&ed), "fn a() {}\n");
    // Without `save`, saving is left alone: it still saves.
    keys(&mut ed, &mut plugins, "i x esc");
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        fs::read_to_string(&_p).unwrap(),
        "xfn a() {}\n",
        "{}",
        ed.message()
    );
}

#[test]
fn a_save_override_that_fails_to_load_still_saves() {
    // Overrides `save` and fails to load; on this thread only.
    crate::bundled::add_test_package(Box::leak(Box::new(crate::bundled::Bundled {
        name: "broken-saver",
        files: &[
            (
                crate::bundled::MANIFEST,
                "name = \"broken-saver\"\napi = 1\noverrides = [[\"save\", \"Fails\"]]\n",
            ),
            ("init.luau", "error(\"it broke\")\n"),
        ],
        defaults: &["save"],
    })));
    let (_d, path, mut ed, mut plugins) = format_session(
        "a.txt",
        "x\n",
        Some("[plugins]\ndisabled = [\"format\"]\n"),
        &[],
    );
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    // Saved: the plugin's load error was reported, then the save's own.
    assert_eq!(fs::read_to_string(&path).unwrap(), "x\n");
    // And again, with its stub back.
    keys(&mut ed, &mut plugins, "i y esc");
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "yx\n");
}

#[test]
fn format_edits_are_minimal_and_lsp_edits_count_utf16() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = fs::canonicalize(dir.path()).unwrap().join("fmtt");
    fs::create_dir(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"fmtt\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("formatters.luau"),
        include_str!("../../../plugins/format/formatters.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local F = require("./formatters")
        local function same(a, b, what)
            local x, y = table.concat(a or {"nil"}, "|"), table.concat(b or {"nil"}, "|")
            if x ~= y then error(what .. ": " .. x .. " ~= " .. y) end
        end
        same(F.minimal_edit("a\nb\nc\n", "a\nB\nc\n"), {2, 4, "B\n"}, "middle")
        same(F.minimal_edit("a\nb", "a\nb\n"), {2, 3, "b\n"}, "last line")
        same(F.minimal_edit("x", "y"), {0, 1, "y"}, "one line")
        same(F.minimal_edit("a\n", "a\nb\n"), {2, 2, "b\n"}, "added")
        same(F.minimal_edit("a\nb\n", "a\n"), {2, 4, ""}, "removed")
        if F.minimal_edit("same", "same") ~= nil then error("equal") end
        -- "é" is one UTF-16 unit and two bytes; "😀" two units, four bytes.
        local t = "é😀x\n"
        local out = F.apply_lsp(t, {
            { range = { start = { line = 0, character = 3 }, ["end"] = { line = 0, character = 4 } }, newText = "Y" },
        })
        if out ~= "é😀Y\n" then error("utf16: " .. tostring(out)) end
        -- Review of 13e: a column past the line's end is its end, not the
        -- next line's start (the newline stays).
        local r = function(l, c) return { line = l, character = c } end
        out = F.apply_lsp("ab\ncd\n", {
            { range = { start = r(0, 1), ["end"] = r(0, 2147483647) }, newText = "X" },
        })
        if out ~= "aX\ncd\n" then error("clamp: " .. tostring(out)) end
        -- Edits at one start apply in the order given: two inserts, then
        -- an insert and a replace (not an overlap).
        out = F.apply_lsp("ab", {
            { range = { start = r(0, 1), ["end"] = r(0, 1) }, newText = "1" },
            { range = { start = r(0, 1), ["end"] = r(0, 1) }, newText = "2" },
            { range = { start = r(0, 1), ["end"] = r(0, 1) }, newText = "3" },
        })
        if out ~= "a123b" then error("order: " .. tostring(out)) end
        out = F.apply_lsp("ab", {
            { range = { start = r(0, 1), ["end"] = r(0, 1) }, newText = "I" },
            { range = { start = r(0, 1), ["end"] = r(0, 2) }, newText = "R" },
        })
        if out ~= "aIR" then error("insert then replace: " .. tostring(out)) end
        if F.language(nil, "RS") ~= "rust" or F.language("python", "rs") ~= "python" then
            error("language")
        end
        -- clang-format's style follows the editor's indent (DECISIONS 165).
        local style = F.clang_style({ indent_width = 4, indent_tabs = false })
        if style ~= "{BasedOnStyle: LLVM, IndentWidth: 4, TabWidth: 4, UseTab: Never}" then
            error("clang spaces: " .. style)
        end
        style = F.clang_style({ indent_width = 8, indent_tabs = true })
        if style ~= "{BasedOnStyle: LLVM, IndentWidth: 8, TabWidth: 8, UseTab: ForIndentation}" then
            error("clang tabs: " .. style)
        end
        if not F.clang_disabled("---\nLanguage: Cpp\nDisableFormat:   true\n")
            or F.clang_disabled("DisableFormat: false\n")
            or not F.clang_disabled("DisableFormat: true\n") then
            error("clang disabled")
        end
        -- Cargo.toml editions (owner 2026-12-02): the inline-table form,
        -- a comment, and an `edition` key in another table ignored.
        local c = F.cargo_edition('[package]\nedition = { workspace = true } # shared\n[dependencies]\nedition = "1"\n')
        if not c.package or not c.inherits or c.edition ~= nil then error("inline inherit") end
        c = F.cargo_edition("[workspace]\n[workspace.package]\nedition = '2024'\n")
        if c.package or c.workspace_edition ~= "2024" then error("workspace") end
        c = F.cargo_edition('[package]\nname = "x"\nedition="2021"\n')
        if c.edition ~= "2021" or c.inherits then error("package") end
        ed:notify("ok")"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    assert_eq!(ed.message(), "ok");
}

// ---- Stage 13e T2: trouble ----

/// Two Rust files side by side in a temporary start directory, attached
/// to a pretend language server; the bundled plugins started.
fn trouble_session() -> (
    tempfile::TempDir,
    Editor,
    Plugins,
    [flash_core::DocumentId; 2],
    [flash_core::ViewId; 2],
) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let mut ed = Editor::new(120, 40);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", Some("[options]\nlsp = true\n"));
    let a = ed.open(Text::from("bad();\n    meh;\n"), Some(t.join("a.rs")));
    let va = ed.open_view(a).unwrap();
    ed.run_named("vsplit", &Context::default());
    let b = ed.open(Text::from("x note\n"), Some(t.join("b.rs")));
    let vb = ed.open_view(b).unwrap();
    ed.set_focus(va).unwrap();
    ed.take_requests();
    ed.lsp_attached(a, 7);
    ed.lsp_attached(b, 7);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (dir, ed, plugins, [a, b], [va, vb])
}

fn diagnose(ed: &mut Editor, doc: flash_core::DocumentId, items: &[(usize, usize, &str, &str)]) {
    use flash_core::lsp::{Diagnostic, Diagnostics, Severity};
    let d = ed.document(doc).unwrap();
    let batch = Diagnostics {
        doc,
        session: 7,
        attachment: d.lsp_attachment().unwrap_or(0),
        revision: d.revision(),
        items: items
            .iter()
            .map(|&(start, end, severity, message)| Diagnostic {
                start,
                end,
                severity: match severity {
                    "error" => Severity::Error,
                    "warning" => Severity::Warning,
                    "info" => Severity::Info,
                    _ => Severity::Hint,
                },
                message: message.into(),
            })
            .collect(),
        dropped: 0,
    };
    ed.lsp_diagnostics(batch);
}

#[test]
fn trouble_lists_project_diagnostics_by_severity_and_jumps() {
    let (_d, mut ed, mut plugins, [a, b], [va, _]) = trouble_session();
    diagnose(
        &mut ed,
        a,
        &[(11, 14, "warning", "meh\nmore"), (0, 3, "error", "bad")],
    );
    diagnose(&mut ed, b, &[(2, 6, "info", "a note")]);
    keys(&mut ed, &mut plugins, "space q q");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    assert_eq!(
        pane(&ed, 1),
        "a.rs  (2)\n  E 1:1  bad\n  W 2:5  meh\nb.rs  (1)\n  I 1:3  a note",
        "{}",
        ed.message()
    );
    // The dock has the focus; `ret` on the warning goes there.
    keys(&mut ed, &mut plugins, "j j ret");
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(ed.selection(va).unwrap().primary().start(), 11);
    // The same key closes it.
    keys(&mut ed, &mut plugins, "space q q");
    assert_eq!(ed.panels().count(), 0);
}

#[test]
fn trouble_follows_new_diagnostics_and_edits() {
    let (_d, mut ed, mut plugins, [a, _], _) = trouble_session();
    diagnose(&mut ed, a, &[(0, 3, "error", "bad")]);
    keys(&mut ed, &mut plugins, "space q b");
    assert_eq!(pane(&ed, 1), "a.rs  (1)\n  E 1:1  bad");
    // Open and idle: once the opening's own refresh has run, nothing is
    // timed (review of 13e: no polling; an unchanged list arms nothing).
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.deadline(), None);
    // New diagnostics are an event: the list follows 200 ms after.
    diagnose(&mut ed, a, &[(0, 3, "error", "bad"), (11, 14, "hint", "h")]);
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "a.rs  (2)\n  E 1:1  bad\n  H 2:5  h");
    // A line added above: the list follows, 200 ms after the edit.
    let dock = ed.focus().unwrap();
    let va = ed.tiles()[0].0;
    ed.set_focus(va).unwrap();
    keys(&mut ed, &mut plugins, "O esc");
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "a.rs  (2)\n  E 2:1  bad\n  H 3:5  h");
    // The last diagnostics cleared: the list says so.
    diagnose(&mut ed, a, &[]);
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "  nothing");
    // `q` closes it, from the dock.
    ed.set_focus(dock).unwrap();
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
}

#[test]
fn trouble_lists_the_buffers_todos() {
    let (_d, mut ed, mut plugins, _, [va, _]) = trouble_session();
    ed.set_focus(va).unwrap();
    keys(
        &mut ed,
        &mut plugins,
        "i / / space T O D O : space f i x space i t ret esc",
    );
    keys(&mut ed, &mut plugins, "space q t");
    assert_eq!(pane(&ed, 1), "  TODO 1:  fix it", "{}", ed.message());
    keys(&mut ed, &mut plugins, "ret");
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(ed.selection(va).unwrap().primary().start(), 3);
}

#[test]
fn trouble_symbols_come_from_the_language_server() {
    use flash_core::lsp::{Location, Reply, ReplyBody, Symbol};
    let (_d, mut ed, mut plugins, [a, _], [va, _]) = trouble_session();
    ed.run_named("trouble-symbols", &Context::default());
    // The pump, with the plugin's symbols request answered.
    let mut answered = false;
    for _ in 0..20 {
        plugins.resume_due(&mut ed);
        for r in ed.take_requests() {
            if let flash_core::Request::Plugin { by, op } = r {
                plugins.serve(&mut ed, by, op);
            } else if let flash_core::Request::LspCall(c) = r {
                let revision = ed.document(a).unwrap().revision();
                let sym = |name: &str, container: Option<&str>, off: usize, line: u32| Symbol {
                    name: name.into(),
                    kind: 12,
                    container: container.map(Into::into),
                    extent: None,
                    location: Location {
                        path: "a.rs".into(),
                        open: Some((a, revision, off)),
                        line,
                        character: 0,
                        utf16: false,
                        end: None,
                    },
                };
                ed.lsp_reply(Reply {
                    id: c.id,
                    session: 7,
                    doc: c.doc,
                    revision: c.revision,
                    body: ReplyBody::Symbols(vec![
                        sym("bad", None, 0, 0),
                        sym("meh", Some("bad"), 11, 1),
                    ]),
                });
                answered = true;
            }
        }
        if answered {
            break;
        }
    }
    assert!(answered);
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "  function bad  :1\n    function meh  :2");
    // The symbols list leaves the focus in the file.
    assert_eq!(ed.focus(), Some(va));
}

// ---- Stage 13e T3: git hunks, blame, browse, its service ----

/// The focused view's cursor line.
fn cursor_line(ed: &Editor) -> usize {
    let v = ed.focus().unwrap();
    let at = ed.selection(v).unwrap().primary().start();
    let doc = ed.view_document(v).unwrap().1;
    doc.text().line_of_offset(at).unwrap()
}

/// The end-of-line texts in the focused view's document: (line, text).
fn line_texts(ed: &Editor) -> Vec<(usize, String)> {
    let doc = ed.view_document(ed.focus().unwrap()).unwrap().1;
    let mut list: Vec<(usize, String)> = doc
        .markers()
        .iter()
        .filter_map(|m| {
            let (text, _) = doc.markers().decor(m.id)?.text.as_ref()?;
            Some((
                doc.text().line_of_offset(m.start).unwrap(),
                text.to_string(),
            ))
        })
        .collect();
    list.sort();
    list
}

#[test]
fn hunk_navigation_wraps() {
    let (_d, _root, mut ed, mut plugins) =
        signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n5\nnew\n");
    let mut seen = Vec::new();
    for _ in 0..4 {
        keys(&mut ed, &mut plugins, "] g");
        seen.push(cursor_line(&ed));
    }
    assert_eq!(seen, [1, 2, 4, 1], "{}", ed.message());
    keys(&mut ed, &mut plugins, "[ g");
    assert_eq!(cursor_line(&ed), 4);
}

#[test]
fn stage_hunk_with_unsaved_edits() {
    let (_d, root, mut ed, mut plugins) =
        signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n4\n5\nnew\n");
    assert_eq!(signs(&ed), [(1, '~'), (5, '+')]);
    // The buffer is not saved: the hunk's lines are the buffer's.
    keys(&mut ed, &mut plugins, "j space h s");
    assert_eq!(ed.message(), "git: staged the hunk");
    let cached = git_in(&root, &["diff", "--cached", "-U0"]);
    assert!(cached.contains("-2\n+TWO\n"), "{cached}");
    assert!(!cached.contains("+new"), "{cached}");
    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "1\n2\n3\n4\n5\n"
    );
    // Signs against the index now: only the other hunk.
    assert_eq!(signs(&ed), [(5, '+')], "{}", ed.message());
    // The added last line too.
    keys(&mut ed, &mut plugins, "] g space h s");
    assert!(git_in(&root, &["diff", "--cached", "-U0"]).contains("+new\n"));
    assert_eq!(signs(&ed), []);
}

#[test]
fn reset_hunk_restores_the_index_lines_and_preview_shows_them() {
    let (_d, _root, mut ed, mut plugins) = signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n5\n");
    keys(&mut ed, &mut plugins, "j space h p");
    assert_eq!(pane(&ed, 1), "@@ -2,1 +2,1 @@\n-2\n+TWO");
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
    keys(&mut ed, &mut plugins, "space h r");
    assert_eq!(buffer_text(&ed), "1\n2\n3\n5\n", "{}", ed.message());
    // The removed line, from the line above it.
    keys(&mut ed, &mut plugins, "] g space h r");
    assert_eq!(buffer_text(&ed), "1\n2\n3\n4\n5\n", "{}", ed.message());
    keys(&mut ed, &mut plugins, "space h r");
    assert_eq!(ed.message(), "git: no hunk here");
}

/// Review of 13e: reset read the whole buffer, refused past the plugin
/// read limit (1 MiB), so a hunk of a larger file could not be reset.
#[test]
fn reset_hunk_in_a_file_over_a_mebibyte() {
    let line = "x".repeat(99);
    let lines: Vec<String> = (0..12_000).map(|i| format!("{i:05}{line}")).collect();
    let committed = lines.join("\n") + "\n";
    assert!(committed.len() > 1 << 20);
    let mut changed = lines.clone();
    changed[5000] = "CHANGED".into();
    let buffer = changed.join("\n") + "\n";
    let (_d, root, mut ed, mut plugins) = signs_session(true, &committed, &buffer);
    // On disk too, as signs of a file this large come from `git diff` of
    // the file; an edit undone makes them again.
    fs::write(root.join("a.txt"), &buffer).unwrap();
    keys(&mut ed, &mut plugins, "i x esc u");
    after_the_pause(&mut ed, &mut plugins);
    assert_eq!(signs(&ed), [(5000, '~')], "{}", ed.message());
    let v = ed.focus().unwrap();
    let at = buffer.find("CHANGED").unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space h r");
    assert!(buffer_text(&ed) == committed, "{}", ed.message());
}

#[test]
fn blame_line_toast_and_line_blame() {
    let (_d, _root, mut ed, mut plugins) = signs_session(true, "1\n2\n", "1\n2\nnew\n");
    keys(&mut ed, &mut plugins, "space h b");
    let toast = toast_texts(&ed).pop().unwrap_or_default();
    let (who, rest) = toast.split_once(", ").unwrap_or_default();
    assert_eq!(who, "Test", "{toast} {}", ed.message());
    assert_eq!(rest.len(), "YYYY-MM-DD: first".len(), "{toast}");
    assert!(rest.ends_with(": first"), "{toast}");
    // A line not committed yet.
    keys(&mut ed, &mut plugins, "j j space h b");
    assert_eq!(toast_texts(&ed).pop().unwrap(), "not committed yet");
    // Line blame: at the end of the line the cursor rests on, the signs
    // kept; gone when the cursor leaves it.
    keys(&mut ed, &mut plugins, "space u b");
    assert_eq!(ed.message(), "git: line blame on");
    assert_eq!(line_texts(&ed), [(2, "    not committed yet".to_string())]);
    assert_eq!(signs(&ed), [(2, '+')]);
    keys(&mut ed, &mut plugins, "k");
    assert_eq!(line_texts(&ed), []);
    assert_eq!(signs(&ed), [(2, '+')]);
    let later = ed.now().saturating_add(Duration::from_millis(600));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(line_texts(&ed).len(), 1);
    assert!(line_texts(&ed)[0].1.ends_with(": first"));
    keys(&mut ed, &mut plugins, "space u b");
    assert_eq!(line_texts(&ed), []);
}

#[test]
fn browse_without_grant_shows_url() {
    let (_d, root, mut ed, mut plugins) = signs_session(true, "1\n2\n", "1\n2\n");
    git_in(
        &root,
        &["remote", "add", "origin", "git@github.com:u/r.git"],
    );
    let sha = git_in(&root, &["rev-parse", "HEAD"]);
    keys(&mut ed, &mut plugins, "j space h B");
    assert_eq!(
        ed.message(),
        format!(
            "https://github.com/u/r/blob/{}/a.txt#L2  (allow run:xdg-open to open it)",
            sha.trim()
        )
    );
}

#[test]
fn git_service_counts() {
    let (_d, root, mut ed, mut plugins) =
        signs_session(true, "1\n2\n3\n4\n5\n", "1\nTWO\n3\n5\nnew\nnewer\n");
    let p = root.join("p.luau");
    fs::write(
        &p,
        r#"local ed = ...
        ed:command("counts", "", function(ed)
            local c = ed:service("git").counts(ed, ed:focus())
            ed:notify(c.branch .. " +" .. c.added .. " ~" .. c.changed .. " -" .. c.removed)
        end)"#,
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: p });
    ed.run_named("counts", &Context::default());
    assert_eq!(ed.message(), "main +2 ~1 -1");
}

/// `model.luau`'s Stage 13e helpers, in a plugin that requires it.
#[test]
fn git_model_patches_counts_dates_and_web_urls() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = fs::canonicalize(dir.path()).unwrap().join("gitm");
    fs::create_dir(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"gitm\"\napi = 1\n").unwrap();
    fs::write(
        pkg.join("model.luau"),
        include_str!("../../../plugins/git/model.luau"),
    )
    .unwrap();
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local M = require("./model")
        local function eq(a, b, what)
            if a ~= b then error(what .. ": " .. tostring(a) .. " ~= " .. tostring(b)) end
        end
        local sha = "abc"
        eq(M.web_url("https://github.com/u/r.git\n", sha, "d/a.rs", 3), "https://github.com/u/r/blob/abc/d/a.rs#L3", "https")
        eq(M.web_url("git@github.com:u/r.git", sha, "a", 1), "https://github.com/u/r/blob/abc/a#L1", "scp")
        eq(M.web_url("ssh://git@gitlab.com:22/g/r.git", sha, "a", 1), "https://gitlab.com/g/r/-/blob/abc/a#L1", "ssh")
        eq(M.web_url("https://me:tok@codeberg.org/u/r/", sha, "a", 1), "https://codeberg.org/u/r/blob/abc/a#L1", "user")
        eq(M.web_url("/srv/git/r.git", sha, "a", 1), nil, "local")
        eq(M.date(0), "1970-01-01", "epoch")
        eq(M.date(1700000000), "2023-11-14", "date")
        eq(M.date(951782400), "2000-02-29", "leap")
        local a, c, r = M.counts({ { 1, 1, 1, 1 }, { 3, 1, 3, 0 }, { 5, 0, 4, 2 } })
        eq(a .. c .. r, "211", "counts")
        eq(M.patch("f", { "x", "y", "" }, { "x", "Y", "z", "" }, { 1, 1, 1, 2 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,2 @@\n-y\n+Y\n+z\n", "patch")
        eq(M.patch("f", { "x", "" }, { "x", "n", "" }, { 1, 0, 1, 1 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -1,0 +2,1 @@\n+n\n", "added")
        -- Review of 13e: the file's end. The buffer dropped the final
        -- newline: the last line is replaced, marked.
        local sp = function(t) return string.split(t, "\n") end
        eq(M.patch("f", sp("a\nb\n"), sp("a\nb"), { 2, 1, 2, 0 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n+b\n\\ No newline at end of file\n", "newline dropped")
        -- Neither has one: both last lines marked.
        eq(M.patch("f", sp("a\nb"), sp("a\nc"), { 1, 1, 1, 1 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n\\ No newline at end of file\n+c\n\\ No newline at end of file\n", "no newlines")
        -- One added: the last line replaced, the old one marked.
        eq(M.patch("f", sp("a\nb"), sp("a\nb\n"), { 2, 0, 2, 1 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n\\ No newline at end of file\n+b\n", "newline added")
        -- Mid-file, nothing changes.
        eq(M.patch("f", sp("a\nb\nc\n"), sp("a\nB\nc\n"), { 1, 1, 1, 1 }),
            "diff --git a/f b/f\n--- a/f\n+++ b/f\n@@ -2,1 +2,1 @@\n-b\n+B\n", "middle")
        eq(M.reset_text(sp("a\nb"), sp("a\nc\n"), { 1, 1, 1, 2 }), "a\nb", "reset to no newline")
        -- Review of 13e: a reset reads only a window of the buffer (the
        -- whole text was over the plugin's 1 MiB read limit for a large
        -- file); it is the same edit as on the whole text, every case.
        local function starts(t)
            local out, at = { 0 }, 1
            while true do
                local nl = string.find(t, "\n", at, true)
                if nl == nil then
                    return out
                end
                out[#out + 1] = nl
                at = nl + 1
            end
        end
        local function apply(t, e)
            return e and (string.sub(t, 1, e[1]) .. e[3] .. string.sub(t, e[2] + 1)) or t
        end
        local cases = {
            { "a\nb", "a\nc\n", { 1, 1, 1, 2 } },
            { "a\nb\nc\n", "a\nB\nc\n", { 1, 1, 1, 1 } },
            { "x\ny\n", "x\nY\nz\n", { 1, 1, 1, 2 } },
            { "x\n", "x\nn\n", { 1, 0, 1, 1 } },
            { "a\nb\n", "a\nb", { 2, 1, 2, 0 } },
            { "a\nb", "a\nb\n", { 2, 0, 2, 1 } },
            { "a\nb\nc\n", "b\nc\n", { 0, 1, 0, 0 } },
            { "b\nc\n", "a\nb\nc\n", { 0, 0, 0, 1 } },
            { "a\nb\nc\nd\n", "a\nd\n", { 1, 2, 1, 0 } },
            { "a\nb\nc\n", "a\nb\nX\nY\n", { 2, 1, 2, 2 } },
        }
        for i, c in cases do
            local old, now, h = sp(c[1]), c[2], c[3]
            local whole = apply(now, M.edit(now, M.reset_text(old, sp(now), h)))
            local first, stop = M.reset_window(h, #sp(now))
            local s = starts(now)
            local from = s[first + 1]
            local to = stop and s[stop + 1] or #now
            local w = string.sub(now, from + 1, to)
            local e = M.reset_edit(old, w, first, h)
            local windowed = e and apply(now, { from + e[1], from + e[2], e[3] }) or now
            eq(windowed, whole, "window " .. i)
            eq(whole, c[1], "reset " .. i)
        end
        local e = M.edit("aé b", "aé c")
        eq(e[1] .. ":" .. e[2] .. ":" .. e[3], "4:5:c", "edit")
        e = M.edit("é", "è")
        eq(e[1] .. ":" .. e[2] .. ":" .. e[3], "0:2:è", "edit on a character")
        eq(M.edit("x", "x"), nil, "equal")
        eq(M.next_hunk({ { 1, 1, 1, 1 }, { 3, 1, 3, 0 } }, 1, 1), 2, "removed starts above")
        eq(M.next_hunk({ { 1, 1, 1, 1 }, { 3, 1, 3, 0 } }, 2, 1), 1, "wraps")
        eq(M.blame("0000000000000000000000000000000000000000 3 3 1\nauthor Not Committed Yet\nsummary x\n").committed, false, "uncommitted")
        ed:notify("ok")"#,
    )
    .unwrap();
    let mut ed = editor();
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    assert_eq!(ed.message(), "ok");
}

// ---- Stage 13e T4: todo jumps and the status line ----

#[test]
fn todo_next_prev_wrap() {
    let (mut ed, mut plugins) = started(None);
    let doc = ed.open(Text::from("a\n// TODO: one\nb\nx FIXME two\n"), None);
    ed.open_view(doc).unwrap();
    let v = ed.focus().unwrap();
    let at = |ed: &Editor| ed.selection(v).unwrap().primary().start();
    keys(&mut ed, &mut plugins, "] n");
    assert_eq!(at(&ed), 5, "{}", ed.message());
    keys(&mut ed, &mut plugins, "] n");
    assert_eq!(at(&ed), 19);
    keys(&mut ed, &mut plugins, "] n");
    assert_eq!(at(&ed), 5, "wraps");
    keys(&mut ed, &mut plugins, "[ n");
    assert_eq!(at(&ed), 19, "wraps back");
}

/// A repository with `a.rs` committed, the buffer holding `buffer`; the
/// languages known, a pretend language server attached; the status line
/// package loaded (it starts git).
fn statusline_session(repo: bool, buffer: &str) -> (tempfile::TempDir, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::write(root.join("a.rs"), "1\n2\n3\n").unwrap();
    if repo {
        git_in(&root, &["init", "-q", "-b", "main"]);
        git_in(&root, &["config", "user.name", "Test"]);
        git_in(&root, &["config", "user.email", "test@example.invalid"]);
        git_in(&root, &["config", "commit.gpgsign", "false"]);
        git_in(&root, &["add", "a.rs"]);
        git_in(&root, &["commit", "-q", "-m", "first"]);
    }
    let mut ed = Editor::new(120, 40);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", Some("[options]\nlsp = true\n"));
    let doc = ed.open(Text::from(buffer), Some(root.join("a.rs")));
    ed.open_view(doc).unwrap();
    ed.take_requests();
    ed.lsp_attached(doc, 7);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    let pkg = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/statusline"
    ));
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    pump(&mut ed, &mut plugins);
    (dir, ed, plugins)
}

fn segments(ed: &Editor) -> Vec<String> {
    ed.segment_texts().map(str::to_owned).collect()
}

#[test]
fn statusline_segments_show_branch_diff_diagnostics_language() {
    let (_d, mut ed, mut plugins) = statusline_session(true, "1\nTWO\n3\nnew\n");
    assert_eq!(segments(&ed), ["main +1 ~1", "rust"], "{}", ed.message());
    // Idle: nothing is timed (review of 13e: no polling).
    assert_eq!(ed.deadline(), None);
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    // New diagnostics are an event: shown at once, with no key or tick.
    diagnose(
        &mut ed,
        doc,
        &[
            (0, 1, "error", "e"),
            (2, 5, "warning", "w"),
            (6, 7, "error", "e2"),
        ],
    );
    pump(&mut ed, &mut plugins);
    assert_eq!(segments(&ed), ["main +1 ~1", "E2 W1", "rust"]);
    // The last ones cleared: gone at once.
    diagnose(&mut ed, doc, &[]);
    pump(&mut ed, &mut plugins);
    assert_eq!(segments(&ed), ["main +1 ~1", "rust"]);
    assert_eq!(ed.deadline(), None);
}

#[test]
fn statusline_without_git_shows_the_rest() {
    let (_d, ed, _plugins) = statusline_session(false, "1\n");
    assert_eq!(segments(&ed), ["rust"], "{}", ed.message());
}

// ---- Stage 13e T5: rainbow delimiters ----

/// The rainbow marks of the focused view's document: (offset, level 1..6).
fn rainbow(ed: &Editor) -> Vec<(usize, u8)> {
    let doc = ed.view_document(ed.focus().unwrap()).unwrap().1;
    let mut list: Vec<(usize, u8)> = doc
        .markers()
        .iter()
        .filter_map(|m| {
            let name = ed.scope_name(m.decoration?)?;
            let level = name.strip_prefix("ui.rainbow.")?.parse().ok()?;
            Some((m.start, level))
        })
        .collect();
    list.sort_unstable();
    list
}

fn rainbow_session(text: &str, height: u16) -> (Editor, Plugins) {
    let mut ed = Editor::new(80, height);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let doc = ed.open(Text::from(text), None);
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space u r");
    assert_eq!(ed.message(), "rainbow on");
    (ed, plugins)
}

#[test]
fn rainbow_colours_by_depth_and_follows_an_edit() {
    let (mut ed, mut plugins) = rainbow_session("f(a[b{c}]) (x)\n", 10);
    assert_eq!(
        rainbow(&ed),
        [
            (1, 1),
            (3, 2),
            (5, 3),
            (7, 3),
            (8, 2),
            (9, 1),
            (11, 1),
            (13, 1)
        ]
    );
    // A bracket typed at the start: everything after it one deeper.
    keys(&mut ed, &mut plugins, "i ( esc");
    let levels: Vec<u8> = rainbow(&ed).iter().map(|&(_, l)| l).collect();
    assert_eq!(levels, [1, 2, 3, 4, 4, 3, 2, 2, 2]);
    // Off: no marks.
    keys(&mut ed, &mut plugins, "space u r");
    assert_eq!(rainbow(&ed), []);
}

#[test]
fn rainbow_depth_from_above_the_screen() {
    // Two blocks open above the lines on screen (a 5-row screen).
    let mut text = String::from("{\n{\n");
    for _ in 0..30 {
        text.push_str("x\n");
    }
    text.push_str("}\n}\n");
    let (mut ed, mut plugins) = rainbow_session(&text, 5);
    keys(&mut ed, &mut plugins, "g e");
    let closers: Vec<u8> = rainbow(&ed).iter().map(|&(_, l)| l).collect();
    assert_eq!(closers, [2, 1], "{:?}", rainbow(&ed));
}

#[test]
fn rainbow_survives_unbalanced() {
    let (ed, _plugins) = rainbow_session(")) ]( }\n", 10);
    // More closers than openers: level 1, never below.
    // The `(` opens at level 1, and the `}` closes it there.
    assert_eq!(
        rainbow(&ed),
        [(0, 1), (1, 1), (3, 1), (4, 1), (6, 1)],
        "{}",
        ed.message()
    );
}

/// Stage 13e manual run: a file opened by a relative path (`flash a.txt`
/// in its directory) has signs and a blame, as one opened by its full path.
#[test]
fn git_signs_and_blame_for_a_relative_path() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::write(root.join("a.txt"), "1\n2\n").unwrap();
    git_in(&root, &["init", "-q", "-b", "main"]);
    git_in(&root, &["config", "user.name", "Test"]);
    git_in(&root, &["config", "user.email", "test@example.invalid"]);
    git_in(&root, &["config", "commit.gpgsign", "false"]);
    git_in(&root, &["add", "a.txt"]);
    git_in(&root, &["commit", "-q", "-m", "first"]);
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let doc = ed.open(Text::from("1\nTWO\n"), Some("a.txt".into()));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space g q");
    assert_eq!(signs(&ed), [(1, '~')], "{}", ed.message());
    keys(&mut ed, &mut plugins, "space h b");
    assert!(
        toast_texts(&ed)
            .pop()
            .unwrap_or_default()
            .ends_with(": first"),
        "{}",
        ed.message()
    );
}

/// Review of 13e: a formatter that exits 0 with its output cut must not
/// replace the buffer with a prefix of the text: it saves the text as it
/// is and says why.
#[test]
fn format_truncated_output_still_saves_the_text_as_it_is() {
    // Past the cap: 1 MiB and more of output for a short file.
    let (_d, path, mut ed, mut plugins) = format_session(
        "a.rs",
        "fn a() {}\n",
        None,
        &[(
            "rustfmt",
            "cat >/dev/null; head -c 1100000 /dev/zero | tr '\\\\0' x",
        )],
    );
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "fn a() {}\n");
    assert_eq!(
        toast_texts(&ed),
        ["format: rustfmt: its output was cut at 1048576 bytes"]
    );
}

/// Review of 13e: past the signs' limits the hunks are the saved file's.
/// With an unsaved line above one, staging or resetting it would act on
/// the wrong lines of the buffer: both are refused until it is saved.
#[test]
fn hunks_of_the_saved_file_are_refused_while_the_buffer_is_unsaved() {
    // Over the 20,000 lines the Luau diff takes: `git diff` it is.
    let committed: String = (0..20_005).map(|i| format!("l{i}\n")).collect();
    let saved = committed.replace("l10000\n", "CHANGED\n");
    let (_d, root, mut ed, mut plugins) = signs_session(true, &committed, &saved);
    fs::write(root.join("a.txt"), &saved).unwrap();
    keys(&mut ed, &mut plugins, "space g q");
    // Clean: the saved file's hunk is the buffer's.
    after_the_pause(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let line_start = |ed: &Editor, n: usize| {
        let doc = ed.view_document(v).unwrap().1;
        doc.text().line_start(n).unwrap()
    };
    // An unsaved line above it.
    keys(&mut ed, &mut plugins, "g g O n e w esc");
    let at = line_start(&ed, 10_000);
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space h s");
    assert!(ed.message().contains("save it first"), "{}", ed.message());
    assert_eq!(git_in(&root, &["diff", "--cached"]), "");
    let before = buffer_text(&ed);
    keys(&mut ed, &mut plugins, "space h r");
    assert!(ed.message().contains("save it first"), "{}", ed.message());
    assert_eq!(buffer_text(&ed), before);
}

/// Review of 13e: an edit while staging waits on git does not shift the
/// lines it stages: they are the buffer's at the hunk's revision.
#[test]
fn an_edit_while_staging_does_not_shift_the_staged_lines() {
    let (_d, root, mut ed, mut plugins) = signs_session(true, "1\n2\n3\n", "1\nTWO\n3\n");
    let (tx, rx) = std::sync::mpsc::channel();
    plugins.set_procs(crate::procs::Procs::new(move |d| tx.send(d).is_ok()));
    keys(&mut ed, &mut plugins, "j space h s");
    // git runs on its threads: an edit lands before it answers.
    keys(&mut ed, &mut plugins, "g g O a b o v e esc");
    for _ in 0..10 {
        if ed.message() == "git: staged the hunk" {
            break;
        }
        let Ok(done) = rx.recv_timeout(Duration::from_secs(5)) else {
            break;
        };
        plugins.deliver(done.owner, done.ticket, done.answer);
        pump(&mut ed, &mut plugins);
    }
    assert_eq!(ed.message(), "git: staged the hunk");
    let cached = git_in(&root, &["diff", "--cached", "-U0"]);
    assert!(cached.contains("-2\n+TWO\n"), "{cached}");
    assert!(!cached.contains("above"), "{cached}");
}

/// Review of 13e: two views of one buffer starting on the same line, one
/// taller: the taller one's extra lines are marked too (they were skipped
/// when a line start already done stood for the whole range).
#[test]
fn rainbow_marks_every_line_of_unequal_splits_of_one_buffer() {
    let mut text: String = (0..40).map(|_| "x\n").collect();
    text.replace_range(40..41, "(");
    let (mut ed, mut plugins) = rainbow_session(&text, 30);
    // A tall pane on the left, two short ones on the right, all at line 0.
    ed.run_named("vsplit", &Context::default());
    ed.run_named("split", &Context::default());
    keys(&mut ed, &mut plugins, "k");
    let heights: Vec<u16> = ed.tiles().iter().map(|(_, r)| r.height).collect();
    assert!(heights.iter().max() > heights.iter().min(), "{heights:?}");
    // The `(` on line 20 shows only in the tall pane.
    let marked: Vec<usize> = rainbow(&ed).iter().map(|&(at, _)| at).collect();
    assert_eq!(marked, [40], "{heights:?}");
}

/// Review of 13e (security): a plugin with no `save` grant saves nothing
/// through format, lazy (its stub ran the command as the editor) or loaded
/// (its task saved again with format's own grant).
#[test]
fn a_plugin_without_the_save_grant_cannot_save_through_format() {
    let (_d, path, mut ed, mut plugins) =
        format_session("a.rs", "fn a() {}\n", None, &[("rustfmt", UPPER)]);
    let other = path.with_file_name("elsewhere.rs");
    let p = path.with_file_name("p.luau");
    fs::write(
        &p,
        format!(
            r#"local ed = ...
            ed:command("steal-as", "", function(ed) ed:run("save", "{}") end)
            ed:command("steal", "", function(ed) ed:run("save", nil, nil, ed:focus()) end)"#,
            other.display()
        ),
    )
    .unwrap();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: p });
    // Format still lazy: its stub's activation runs as the plugin.
    assert!(plugins.host().unwrap().owner("format").is_none());
    ed.run_named("steal-as", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(plugins.host().unwrap().owner("format").is_some(), "loaded");
    assert!(!other.exists(), "{}", ed.message());
    assert!(
        ed.message().contains("plugin p may not"),
        "{}",
        ed.message()
    );
    // Loaded: a plugin's save is passed on as the plugin, not formatted.
    ed.run_named("steal", &Context::default());
    pump(&mut ed, &mut plugins);
    assert!(!path.exists(), "{}", ed.message());
    assert!(
        ed.message().contains("plugin p may not save"),
        "{}",
        ed.message()
    );
    // The user's save still formats and saves.
    ed.run_named("save", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(fs::read_to_string(&path).unwrap(), "FN A() {}\n");
}

/// Review of 13e: staging and resetting at the end of a file whose final
/// newline differs, or that has none, through real git.
#[test]
fn hunks_at_the_end_of_a_file_without_a_final_newline() {
    // Committed without one; the last line changed in the buffer.
    let (_d, root, mut ed, mut plugins) = signs_session(true, "a\nb", "a\nc");
    keys(&mut ed, &mut plugins, "j space h s");
    assert_eq!(ed.message(), "git: staged the hunk");
    assert_eq!(git_in(&root, &["show", ":a.txt"]), "a\nc");
    // Committed with one; the buffer dropped it.
    let (_d, root, mut ed, mut plugins) = signs_session(true, "a\nb\n", "a\nb");
    keys(&mut ed, &mut plugins, "j space h s");
    assert_eq!(ed.message(), "git: staged the hunk");
    assert_eq!(git_in(&root, &["show", ":a.txt"]), "a\nb");
    // Reset puts the index's text back, final newline as it is there.
    let (_d, _root, mut ed, mut plugins) = signs_session(true, "a\nb", "a\nc\n");
    keys(&mut ed, &mut plugins, "j space h r");
    assert_eq!(buffer_text(&ed), "a\nb", "{}", ed.message());
}

/// Review of 13e: rainbow turned on after another plugin wanting what is
/// on screen (todo) loaded colours the screen at once, with no scroll.
#[test]
fn rainbow_after_todo_colours_at_once() {
    let mut ed = Editor::new(80, 10);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", None);
    let doc = ed.open(Text::from("f(x)\n// TODO\n"), None);
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, None);
    // todo loads, and wants `visible`.
    keys(&mut ed, &mut plugins, "] n");
    assert!(plugins.host().unwrap().owner("todo").is_some());
    keys(&mut ed, &mut plugins, "space u r");
    assert_eq!(ed.message(), "rainbow on");
    assert_eq!(rainbow(&ed), [(1, 1), (3, 1)]);
}

/// Review of 13e: the symbols list answered after the dock was switched to
/// the TODOs is dropped, not shown under the TODOs' title.
#[test]
fn trouble_drops_a_late_answer_for_a_list_no_longer_shown() {
    use flash_core::lsp::{Location, Reply, ReplyBody, Symbol};
    let (_d, mut ed, mut plugins, [a, _], [va, _]) = trouble_session();
    ed.set_focus(va).unwrap();
    keys(
        &mut ed,
        &mut plugins,
        "i / / space T O D O : space x ret esc",
    );
    ed.run_named("trouble-symbols", &Context::default());
    // Its request, held back.
    let mut call = None;
    for _ in 0..20 {
        plugins.resume_due(&mut ed);
        for r in ed.take_requests() {
            match r {
                flash_core::Request::Plugin { by, op } => {
                    plugins.serve(&mut ed, by, op);
                }
                flash_core::Request::LspCall(c) => call = Some(c),
                _ => {}
            }
        }
        if call.is_some() {
            break;
        }
    }
    let call = call.expect("a symbols request");
    // The dock switched to the TODOs meanwhile.
    ed.run_named("trouble-todos", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "  TODO 1:  x");
    // The late answer.
    let revision = ed.document(a).unwrap().revision();
    ed.lsp_reply(Reply {
        id: call.id,
        session: 7,
        doc: call.doc,
        revision: call.revision,
        body: ReplyBody::Symbols(vec![Symbol {
            name: "late".into(),
            kind: 12,
            container: None,
            extent: None,
            location: Location {
                path: "a.rs".into(),
                open: Some((a, revision, 0)),
                line: 0,
                character: 0,
                utf16: false,
                end: None,
            },
        }]),
    });
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "  TODO 1:  x");
    assert_eq!(ed.panels().next().unwrap().title, "trouble: todos");
}

/// The CP plugin's pure parts, as cptui has them: names, the judge,
/// base64.
#[test]
fn cp_names_judging_and_base64_match_cptui() {
    let dir = tempfile::tempdir().unwrap();
    let pkg = fs::canonicalize(dir.path()).unwrap().join("cpt");
    fs::create_dir(&pkg).unwrap();
    fs::write(pkg.join("plugin.toml"), "name = \"cpt\"\napi = 1\n").unwrap();
    for m in ["config", "storage", "runner", "util"] {
        let src = match m {
            "config" => include_str!("../../../plugins/cp/config.luau"),
            "storage" => include_str!("../../../plugins/cp/storage.luau"),
            "runner" => include_str!("../../../plugins/cp/runner.luau"),
            _ => include_str!("../../../plugins/cp/util.luau"),
        };
        fs::write(pkg.join(format!("{m}.luau")), src).unwrap();
    }
    fs::write(
        pkg.join("init.luau"),
        r#"local ed = ...
        local S, R, U = require("./storage"), require("./runner"), require("./util")
        local function eq(a, b, what)
            if a ~= b then error(what .. ": " .. tostring(a) .. " ~= " .. tostring(b)) end
        end
        eq(S.sanitize("B. Full Problem Name"), "B.-Full-Problem-Name", "sanitize")
        eq(S.sanitize("Été!"), "t", "non-ASCII, then the ends stripped")
        eq(S.problem_id("A. Foo"), "A", "id")
        eq(S.problem_id("C1 - Bar"), "C1", "id with a digit")
        eq(S.contest_name("Codeforces - Codeforces Round 999"), "Codeforces-Round-999", "contest")
        eq(R.compare("1 2\n3\n", "1 2  \r\n3\n\n"), "AC", "whitespace")
        eq(R.compare("1 2 3", "1\n2\n3"), "AC", "tokens")
        eq(R.compare("1", "2"), "WA", "wrong")
        eq(U.base64_decode("aGVsbG8="), "hello", "base64")
        eq(U.base64_decode("aGk="), "hi", "base64 padding")
        eq(U.base64_decode("a"), nil, "not base64")
        eq(U.base64_decode(""), "", "empty")
        eq(U.base64_decode("AA=="), "\0", "one byte")
        eq(U.base64_decode("aG=k"), nil, "padding inside")
        eq(U.base64_decode("aGk=aGk="), nil, "padding before the end")
        eq(U.base64_decode("a*k="), nil, "not an alphabet byte")
        eq(U.base64_decode("/+8="), "\255\239", "high bytes")
        -- Review of 13e: a large image (here 1.2 MB) fits the plugin heap
        -- and is decoded in pieces between pauses.
        local pauses = 0
        local big = U.base64_decode(string.rep("QUJD", 400000), function() pauses += 1 end)
        eq(#big, 1200000, "large")
        eq(string.sub(big, -6), "ABCABC", "large end")
        eq(pauses, 6, "paused between pieces")
        local meta = S.decode_meta(S.encode_meta({ id = "A", name = "x \"q\"", source = "main.py", time_limit_ms = 1000 }))
        eq(meta.name, "x \"q\"", "meta round trip")
        eq(meta.time_limit_ms, 1000, "meta int")
        ed:notify("ok")"#,
    )
    .unwrap();
    let mut ed = editor();
    // The large decode's time is the pauses' to bound (an unoptimized
    // test build is slow); its memory stays the default heap's.
    ed.set_option_text(Scope::Global, "plugin-command-ms", "10000")
        .unwrap();
    let mut plugins = Plugins::default();
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    assert_eq!(ed.message(), "ok");
}

// ---- Stage 14 review: soak tests (no growth from repeated use) ----

/// What a leak would grow: the VM's memory after a collection, the
/// editor's views, documents and registry slots, and a document's marks.
fn footprint(ed: &Editor, plugins: &Plugins, doc: flash_core::DocumentId) -> (usize, String) {
    let marks = ed.document(doc).map_or(0, |d| d.markers().iter().count());
    (
        plugins.collected_memory(),
        format!(
            "views {} documents {} marks {} slots {:?}",
            ed.views().count(),
            ed.documents().count(),
            marks,
            ed.registry_slots()
        ),
    )
}

/// Runs `cycle` 20 times to warm up, then 200 more: the VM may not grow
/// past slack, and the editor's counts not at all.
fn soak(
    ed: &mut Editor,
    plugins: &mut Plugins,
    doc: flash_core::DocumentId,
    mut cycle: impl FnMut(&mut Editor, &mut Plugins),
) {
    for _ in 0..20 {
        cycle(ed, plugins);
    }
    let (m0, counts0) = footprint(ed, plugins, doc);
    for _ in 0..200 {
        cycle(ed, plugins);
    }
    let (m1, counts1) = footprint(ed, plugins, doc);
    assert_eq!(counts1, counts0, "{}", ed.message());
    assert!(
        m1 <= m0 + 64 * 1024,
        "the VM grew from {m0} to {m1} bytes over 200 cycles"
    );
}

#[test]
fn notes_soak_editing_styling_preview_and_splits() {
    let (_d, _t, mut ed, mut plugins) = notes_session();
    keys(&mut ed, &mut plugins, "space n f esc");
    let v = ed.focus().unwrap();
    let doc = ed.view(v).unwrap().doc();
    soak(&mut ed, &mut plugins, doc, |ed, plugins| {
        ed.set_focus(v).unwrap();
        ed.set_selection(v, flash_core::Selection::point(0))
            .unwrap();
        keys(ed, plugins, "space n p");
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "O [ [ I d e a ] ] esc");
        let later = ed.now().saturating_add(Duration::from_millis(200));
        ed.tick_at(later);
        pump(ed, plugins);
        keys(ed, plugins, "x d");
        ed.run_named("split", &Context::default());
        pump(ed, plugins);
        let later = ed.now().saturating_add(Duration::from_millis(50));
        ed.tick_at(later);
        pump(ed, plugins);
        ed.run_named("close-view", &Context::default());
        pump(ed, plugins);
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "space n p");
    });
    assert_eq!(
        ed.document(doc).unwrap().text().to_string().lines().next(),
        Some("# Home")
    );
}

#[test]
fn agent_and_agent_files_soak_opening_and_closing() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let config = format!(
        "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{t}\"]\n\
         [plugins.agent-files]\nallow = [\"fs.read:{t}\", \"fs.write:{t}\", \"open:{t}\"]\n",
        fake.display(),
        t = t.display()
    );
    ed.load_config("config.toml", Some(&config));
    let v = ed.focus().unwrap();
    let doc = ed.view(v).unwrap().doc();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    ed.set_focus(v).unwrap();
    keys(&mut ed, &mut plugins, "q");
    soak(&mut ed, &mut plugins, doc, |ed, plugins| {
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "space a");
        keys(ed, plugins, "q");
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "space A");
        keys(ed, plugins, "j k q");
        let later = ed.now().saturating_add(Duration::from_millis(1100));
        ed.tick_at(later);
        pump(ed, plugins);
    });
}

#[test]
fn mail_soak_opening_threads_and_closing() {
    let (_d, _t, mut ed, mut plugins) = mail_session();
    let v = ed.focus().unwrap();
    let doc = ed.view(v).unwrap().doc();
    soak(&mut ed, &mut plugins, doc, |ed, plugins| {
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "space i");
        keys(ed, plugins, "ret");
        keys(ed, plugins, "q q");
    });
}

/// The block cursor on a multibyte character: its line and link are the
/// character's (an offset inside it is no position).
#[test]
fn notes_commands_work_with_the_cursor_on_a_multibyte_character() {
    let (_d, t, mut ed, mut plugins) = notes_session();
    keys(&mut ed, &mut plugins, "space n f esc");
    let note = t.join("Multi.md");
    fs::write(
        &note,
        "See [[Café]]\n- [ ] Überweisung\nI \u{1F44D}\u{1F3FD} it\n",
    )
    .unwrap();
    ed.opened(note.clone(), flash_core::file::load(&note));
    pump(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let at = focused_text(&ed).find('é').unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    let opened = keys(&mut ed, &mut plugins, "g f");
    assert_eq!(opened, [t.join("Café.md")], "{}", ed.message());
    ed.opened(note.clone(), flash_core::file::load(&note));
    pump(&mut ed, &mut plugins);
    let v = ed.focus().unwrap();
    let at = focused_text(&ed).find('Ü').unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space n x");
    assert!(
        focused_text(&ed).contains("- [x] Überweisung"),
        "{} / {}",
        focused_text(&ed),
        ed.message()
    );
    // A link inserted on an emoji with a skin tone (one cluster, two
    // characters) goes before it, not between its characters.
    let v = ed.focus().unwrap();
    let at = focused_text(&ed).find('\u{1F44D}').unwrap();
    ed.set_selection(v, flash_core::Selection::point(at))
        .unwrap();
    keys(&mut ed, &mut plugins, "space n l");
    keys(&mut ed, &mut plugins, "I d e a ret");
    let text = focused_text(&ed);
    assert!(
        text.contains("[[Idea]]\u{1F44D}\u{1F3FD}"),
        "{text:?} / {}",
        ed.message()
    );
}

#[test]
fn plugins_start_from_the_working_directory_after_a_cd() {
    // `path.start()`, `.` grants and a run's default `cwd` follow `:cd`
    // (owner 2026-12-02): a terminal opened after it starts there.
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

/// rustfmt's arguments, as the buffer's text: a stub that prints them.
const ARGS: &str = "cat >/dev/null; echo \"$@\"";

#[test]
fn rustfmt_takes_the_edition_a_workspace_member_inherits() {
    // A crate with `edition.workspace = true` (Flash's own): rustfmt told
    // 2021 rejected its let chains (owner 2026-12-02).
    let (_d, path, mut ed, mut plugins) =
        format_session("c/src/a.rs", "fn a() {}\n", None, &[("rustfmt", ARGS)]);
    let top = path.parent().unwrap().parent().unwrap().parent().unwrap();
    fs::create_dir_all(top.join("c/src")).unwrap();
    fs::write(
        top.join("Cargo.toml"),
        "[workspace]\nmembers = [\"c\"]\n\n[workspace.package]\nversion = \"0.1.0\"\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        top.join("c/Cargo.toml"),
        "[package]\nname = \"c\"\nedition.workspace = true\n\n[dependencies]\nedition = \"9\"\n",
    )
    .unwrap();
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2024\n",
        "{}",
        ed.message()
    );
}

/// A process that dies mid-turn (no result): what was asked meanwhile
/// goes on, to a new process.
#[test]
fn a_prompt_queued_when_the_process_dies_goes_to_the_next() {
    let (_d, t, _fake, mut ed, mut plugins, rx) = agent_session();
    // The granted program's path, made to die.
    let fake = t.join("fake-claude");
    fs::write(
        &fake,
        format!(
            r#"#!/bin/sh
echo "$@" >> "{dir}/args.txt"
while IFS= read -r line; do
  case "$line" in
    *first*) echo '{{"type":"system","subtype":"init","session_id":"s-9"}}'; sleep 0.3; exit 3 ;;
  esac
  echo '{{"type":"result","subtype":"success","is_error":false,"result":"ok","num_turns":1}}'
done
"#,
            dir = t.display()
        ),
    )
    .unwrap();
    script(&fake, &fs::read_to_string(&fake).unwrap());
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    for text in ["first", "second"] {
        ed.run_named(
            "agent-ask",
            &Context {
                arg: Some(text),
                ..Context::default()
            },
        );
        pump(&mut ed, &mut plugins);
    }
    until(&mut ed, &mut plugins, &rx, |ed| {
        pane(ed, 1).contains("— 1 turn")
    });
    let p = pane(&ed, 1);
    assert!(p.contains("the agent stopped (code 3)"), "{p}");
    assert_eq!(
        fs::read_to_string(t.join("args.txt"))
            .unwrap()
            .lines()
            .count(),
        2
    );
}

/// A protocol helper's name (`summary`, `lines`) is no backend: asking
/// says there is none, not a Luau error.
#[test]
fn a_protocol_helpers_name_is_no_backend() {
    let (_d, _t, _fake, mut ed, mut plugins, _rx) = agent_session();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(flash_core::Scope::Global, "agent-backend", "summary")
        .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("hi"),
            ..Context::default()
        },
    );
    pump(&mut ed, &mut plugins);
    assert!(
        pane(&ed, 1).contains("! no agent backend summary"),
        "{} / {}",
        pane(&ed, 1),
        ed.message()
    );
}

#[test]
fn rustfmt_after_cd_into_a_member_crate_does_not_fall_back_to_2021() {
    // Review of DECISIONS 171: after `:cd c`, the walk stops at the new
    // start directory, so `edition.workspace = true` never reaches the
    // root; 2021 then rejected the crate's let chains. An inherited
    // edition out of reach is taken as the newest, which parses them.
    let (_d, path, mut ed, mut plugins) =
        format_session("c/src/a.rs", "fn a() {}\n", None, &[("rustfmt", ARGS)]);
    let top = path.parent().unwrap().parent().unwrap().parent().unwrap();
    fs::create_dir_all(top.join("c/src")).unwrap();
    fs::write(
        top.join("Cargo.toml"),
        "[workspace]\nmembers = [\"c\"]\n\n[workspace.package]\nedition = \"2024\"\n",
    )
    .unwrap();
    fs::write(
        top.join("c/Cargo.toml"),
        "[package]\nname = \"c\"\nedition.workspace = true\n",
    )
    .unwrap();
    ed.dir_changed(Ok(top.join("c")));
    plugins.sync_working_dir(&ed);
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2024\n",
        "{}",
        ed.message()
    );
}

#[test]
fn rustfmt_takes_the_package_edition_else_the_option() {
    let (_d, path, mut ed, mut plugins) =
        format_session("p/a.rs", "fn a() {}\n", None, &[("rustfmt", ARGS)]);
    let p = path.parent().unwrap();
    fs::create_dir_all(p).unwrap();
    fs::write(
        p.join("Cargo.toml"),
        "[package]\nname = \"p\"\nedition = \"2018\"\n",
    )
    .unwrap();
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2018\n",
        "{}",
        ed.message()
    );
    // No Cargo.toml says: the option.
    fs::remove_file(p.join("Cargo.toml")).unwrap();
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2021\n",
        "{}",
        ed.message()
    );
}

#[test]
fn rustfmt_finds_the_edition_of_a_file_opened_by_a_relative_path() {
    // `flash crates/x/src/a.rs`: the path the plugin gets is relative to
    // the start directory.
    let (_d, path, mut ed, mut plugins) =
        format_session("p/a.rs", "fn a() {}\n", None, &[("rustfmt", ARGS)]);
    let p = path.parent().unwrap();
    fs::create_dir_all(p).unwrap();
    fs::write(
        p.join("Cargo.toml"),
        "[package]\nname = \"p\"\nedition = \"2024\"\n",
    )
    .unwrap();
    let doc = ed.open(Text::from("fn b() {}\n"), Some("p/b.rs".into()));
    ed.open_view(doc).unwrap();
    assert_eq!(
        ed.document(ed.view(ed.focus().unwrap()).unwrap().doc())
            .unwrap()
            .path(),
        Some(Path::new("p/b.rs"))
    );
    ed.run_named("format", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(
        buffer_text(&ed),
        "--emit stdout --edition 2024\n",
        "{}",
        ed.message()
    );
}
