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
        shown.contains("f    picker-files") && shown.contains("w    +prefix"),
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
  echo "$line" >> "{dir}/stdin.txt"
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
            "[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{}\"]\n",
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
fn the_agent_streams_a_turn_notes_its_edits_and_reloads_the_file() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let file = t.join("a.txt");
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
    assert!(
        log.contains(&format!("  ⚙ Edit {}\n", file.display())),
        "{log}"
    );
    assert!(log.contains("  ⚙ Bash false\n    ✗ exit 1\n"), "{log}");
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
    ed.load_config("config.toml", Some("[plugins.agent]\nallow = []\n"));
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
        log.contains("◆ echo\necho: hello\n  ⚙ Write /tmp/x\n  — 1 turn\n"),
        "{log}"
    );
}

#[test]
fn agent_files_lists_the_agents_edit_signs_it_and_reverts_it() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let config = format!(
        "[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{t}\"]\n\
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
    // g f off a link does what it did (here: no file under the cursor).
    let v = ed.focus().unwrap();
    ed.set_selection(v, flash_core::Selection::point(0))
        .unwrap();
    assert!(keys(&mut ed, &mut plugins, "g f").is_empty());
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
            "#!/bin/sh\necho \"$@\" > {t}/sendargs\ncat > {t}/sent.eml\n",
            t = t.display()
        ),
    );
    let mut ed = Editor::new(160, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some(&format!(
            "[plugins.mail]\nallow = [\"run:{}\", \"run:{}\"]\n",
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

#[test]
fn mail_lists_threads_reads_one_tags_and_replies() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    keys(&mut ed, &mut plugins, "space m");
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
        "i N o o n space i s space g o o d . esc C-c C-c",
    );
    let sent = fs::read_to_string(t.join("sent.eml")).unwrap();
    assert_eq!(fs::read_to_string(t.join("sendargs")).unwrap(), "-t\n");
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

#[test]
fn a_mail_without_a_recipient_is_not_sent() {
    let (_d, t, mut ed, mut plugins) = mail_session();
    keys(&mut ed, &mut plugins, "space M");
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

// ---- Stage 13b T5: CP ----

#[test]
fn cp_judges_a_problem_ac_wa_tle_re() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let p = root.join("problems/sum");
    fs::create_dir_all(p.join("tests")).unwrap();
    // Sums two numbers, except: 7 7 sleeps (TLE), 0 0 crashes (RE),
    // 1 1 prints 3 (WA).
    fs::write(
        p.join("main.py"),
        "import sys, time\na, b = map(int, sys.stdin.read().split())\nif a == 7: time.sleep(10)\nif a == 0: sys.exit(3)\nprint(3 if a == 1 else a + b)\n",
    )
    .unwrap();
    for (n, input, output) in [
        ("1", "2 3\n", "5\n"),
        ("2", "1 1\n", "2\n"),
        ("3", "7 7\n", "14\n"),
        ("10", "0 0\n", "0\n"),
    ] {
        fs::write(p.join(format!("tests/{n}.in")), input).unwrap();
        fs::write(p.join(format!("tests/{n}.out")), output).unwrap();
    }
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some("[plugins.cp]\nallow = [\"run:python3\", \"run:./problems/\", \"fs.read:.\", \"fs.write:.\", \"open:.\"]\n"),
    );
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("x"), Some(p.join("main.py")));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(ed.message(), "cp: sum: 1/4 passed", "{}", ed.message());
    let out = pane(&ed, 1);
    let verdicts: Vec<&str> = out
        .lines()
        .filter(|l| l.starts_with("test "))
        .map(|l| l.split_whitespace().nth(2).unwrap())
        .collect();
    assert_eq!(verdicts, ["AC", "WA", "TLE", "RE"], "{out}");
    assert!(out.contains("expected \"2\", got \"3\""), "{out}");
    assert!(out.contains("(exit 3)"), "{out}");
}

#[test]
fn cp_without_its_grants_says_what_to_allow() {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir_all(root.join("problems/a/tests")).unwrap();
    fs::write(root.join("problems/a/main.py"), "print(1)\n").unwrap();
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    let doc = ed.open(Text::from("x"), Some(root.join("problems/a/main.py")));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space t");
    let out = pane(&ed, 1);
    assert!(
        out.contains("may not read") && out.contains("[plugins.cp] allow"),
        "{out}"
    );
}

#[test]
fn cp_compiles_cpp_and_reports_a_compile_error() {
    if crate::procs::find_on_path("g++").is_none() {
        eprintln!("no g++ on PATH: skipped");
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    let p = root.join("problems/echo");
    fs::create_dir_all(p.join("tests")).unwrap();
    fs::write(p.join("main.cpp"), "int main() { return x; }\n").unwrap();
    fs::write(p.join("tests/1.in"), "42\n").unwrap();
    fs::write(p.join("tests/1.out"), "42\n").unwrap();
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config(
        "config.toml",
        Some("[plugins.cp]\nallow = [\"run:g++\", \"run:./problems/\", \"fs.read:.\", \"fs.write:.\", \"open:.\"]\n"),
    );
    let doc = ed.open(Text::from("x"), Some(p.join("main.cpp")));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    keys(&mut ed, &mut plugins, "space t");
    assert!(pane(&ed, 1).starts_with("CE"), "{}", pane(&ed, 1));
    fs::write(
        p.join("main.cpp"),
        "#include <iostream>\nint main() { long x; std::cin >> x; std::cout << x << \"\\n\"; }\n",
    )
    .unwrap();
    keys(&mut ed, &mut plugins, "space t");
    assert_eq!(ed.message(), "cp: echo: 1/1 passed", "{}", pane(&ed, 1));
}
