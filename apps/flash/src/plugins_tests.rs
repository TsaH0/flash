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
