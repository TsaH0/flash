//! Loading, unloading and reloading plugins by name, and who may
//! (Stage 12c T2, DECISIONS 139–142).

use std::cell::Cell;
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

use dragon_core::{
    Context, Editor, Effects, Event, ModeId, PluginOp, Request, Text, ViewId, parse_sequence,
};

use dragon_core::marker::MarkerSpec;

use super::*;

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(
        view,
        dragon_core::Selection::single(dragon_core::Range::new(0, 1)),
    )
    .unwrap();
    (ed, view)
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

/// Fake files, and how many reads were made.
struct Files {
    files: HashMap<PathBuf, String>,
    reads: Cell<usize>,
}

impl Files {
    fn new(files: &[(&str, &str)]) -> Files {
        Files {
            files: files
                .iter()
                .map(|&(p, s)| (PathBuf::from(p), s.to_owned()))
                .collect(),
            reads: Cell::new(0),
        }
    }

    fn read(&self, path: &Path) -> io::Result<Loaded> {
        self.reads.set(self.reads.get() + 1);
        self.files
            .get(path)
            .map(|s| Loaded::File {
                path: path.to_owned(),
                source: s.clone(),
            })
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "not found"))
    }
}

/// Serves every plugin request the editor queued.
fn serve_all(h: &mut Host, ed: &mut Editor, files: &Files) -> Effects {
    let mut fx = Effects::default();
    for request in ed.take_requests() {
        if let Request::Plugin { by, op } = request {
            fx = fx.or(h.serve(ed, by, op, &|p| files.read(p)));
        }
    }
    fx
}

fn user(h: &mut Host, ed: &mut Editor, op: PluginOp, files: &Files) -> Effects {
    h.serve(ed, Owner::BUILTIN, op, &|p| files.read(p))
}

const HELLO: &str = r#"
    local ed = ...
    ed:command("hello", "", function(ed) ed:notify("hello 1") end)
"#;

#[test]
fn loading_a_name_twice_is_refused() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let files = Files::new(&[("lines.luau", HELLO), ("other/lines.luau", HELLO)]);
    let load = |p: &str| PluginOp::Load { path: p.into() };
    user(&mut h, &mut ed, load("lines.luau"), &files);
    assert_eq!(ed.message(), "loaded lines");
    user(&mut h, &mut ed, load("other/lines.luau"), &files);
    assert_eq!(ed.message(), "lines is already loaded; plugin-reload lines");
    assert_eq!(h.names().collect::<Vec<_>>(), ["lines"]);
}

#[test]
fn reload_with_a_syntax_error_keeps_the_old_version() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let mut files = Files::new(&[("p.luau", HELLO)]);
    user(
        &mut h,
        &mut ed,
        PluginOp::Load {
            path: "p.luau".into(),
        },
        &files,
    );
    files.files.insert("p.luau".into(), "local x = ".into());
    user(
        &mut h,
        &mut ed,
        PluginOp::Reload { name: "p".into() },
        &files,
    );
    assert!(
        ed.message().starts_with("p: cannot load:"),
        "{}",
        ed.message()
    );
    ed.run_named("hello", &Context::default());
    assert_eq!(ed.message(), "hello 1", "the old version still runs");
}

#[test]
fn reload_with_a_runtime_error_leaves_it_unloaded_and_says_so() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let mut files = Files::new(&[("p.luau", HELLO)]);
    user(
        &mut h,
        &mut ed,
        PluginOp::Load {
            path: "p.luau".into(),
        },
        &files,
    );
    files
        .files
        .insert("p.luau".into(), r#"error("broken")"#.into());
    user(
        &mut h,
        &mut ed,
        PluginOp::Reload { name: "p".into() },
        &files,
    );
    assert!(ed.message().contains("broken"), "{}", ed.message());
    assert!(ed.message().ends_with("; unloaded"), "{}", ed.message());
    assert_eq!(h.owner("p"), None);
    assert_eq!(ed.commands().id("hello"), None);
}

#[test]
fn reload_reads_the_new_version() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let mut files = Files::new(&[("p.luau", HELLO)]);
    user(
        &mut h,
        &mut ed,
        PluginOp::Load {
            path: "p.luau".into(),
        },
        &files,
    );
    files
        .files
        .insert("p.luau".into(), HELLO.replace("hello 1", "hello 2"));
    user(
        &mut h,
        &mut ed,
        PluginOp::Reload { name: "p".into() },
        &files,
    );
    assert_eq!(ed.message(), "reloaded p");
    ed.run_named("hello", &Context::default());
    assert_eq!(ed.message(), "hello 2");
}

#[test]
fn a_plugin_cannot_load_through_a_user_command() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"
        local ed = ...
        ed:command("sneak", "", function(ed) ed:run("plugin-load", "/etc/passwd") end)
        "#,
    )
    .unwrap();
    let files = Files::new(&[]);
    ed.run_named("sneak", &Context::default());
    serve_all(&mut h, &mut ed, &files);
    assert_eq!(ed.message(), "plugin p may not load plugins");
    assert_eq!(files.reads.get(), 0, "nothing was read");
    assert_eq!(h.names().collect::<Vec<_>>(), ["p"]);
}

#[test]
fn a_plugin_cannot_unload_another() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(&mut ed, "q", HELLO).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"
        local ed = ...
        ed:command("evict", "", function(ed) ed:run("plugin-unload", "q") end)
        "#,
    )
    .unwrap();
    ed.run_named("evict", &Context::default());
    serve_all(&mut h, &mut ed, &Files::new(&[]));
    assert_eq!(ed.message(), "plugin p may not unload plugins");
    assert!(h.owner("q").is_some());
}

#[test]
fn the_init_plugin_may_load_and_a_plugin_may_unload_itself() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let files = Files::new(&[(
        "/cfg/dragon/p.luau",
        r#"
        local ed = ...
        ed:command("leave", "", function(ed) ed:run("plugin-unload", "p") end)
        "#,
    )]);
    h.load_init(
        &mut ed,
        Path::new("/cfg/dragon/init.luau"),
        r#"local ed = ... ed:run("plugin-load", "p.luau")"#,
    )
    .unwrap();
    serve_all(&mut h, &mut ed, &files);
    assert_eq!(h.names().collect::<Vec<_>>(), ["init", "p"]);
    ed.run_named("leave", &Context::default());
    serve_all(&mut h, &mut ed, &files);
    assert_eq!(h.owner("p"), None, "p unloaded itself");
}

#[test]
fn a_file_named_init_loaded_by_the_user_is_not_the_init_script() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let files = Files::new(&[
        (
            "x/init.luau",
            r#"
            local ed = ...
            ed:command("grab", "", function(ed) ed:run("plugin-load", "y.luau") end)
            "#,
        ),
        ("x/y.luau", HELLO),
    ]);
    user(
        &mut h,
        &mut ed,
        PluginOp::Load {
            path: "x/init.luau".into(),
        },
        &files,
    );
    ed.run_named("grab", &Context::default());
    serve_all(&mut h, &mut ed, &files);
    assert_eq!(ed.message(), "plugin init may not load plugins");
}

#[test]
fn unloading_in_use_restores_mode_keys_overrides_and_markers() {
    let (mut ed, v) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(
        &mut ed,
        "p",
        r#"
        local ed = ...
        ed:mode("pm")
        ed:command("p-x", "", function(ed) ed:notify("x") end)
        ed:bind("normal", { Q = "p-x" })
        ed:set_mode(ed:focus(), "pm")
        "#,
    )
    .unwrap();
    let owner = h.owner("p").unwrap();
    ed.override_command("delete-selection", owner, "", |ed, _| ed.notify("mine"))
        .unwrap();
    let ns = ed.register_namespace("p", owner).unwrap();
    let doc = ed.view(v).unwrap().doc();
    ed.add_marker(doc, MarkerSpec::new(0, 1, ns, owner))
        .unwrap();
    assert_ne!(ed.view(v).unwrap().mode(), ModeId::NORMAL);

    let fx = h.unload(&mut ed, "p").unwrap();
    assert!(fx.mode && fx.markers && fx.selection, "{fx:?}");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(ed.view_document(v).unwrap().1.markers().len(), 0);
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "bc", "the native delete is back");
    ed.notify("");
    press(&mut ed, "Q");
    assert_ne!(ed.message(), "x", "the key layer went");
    assert_eq!(h.unload(&mut ed, "p"), None);
}

#[test]
fn a_thousand_reloads_keep_memory_and_slots() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    h.load(&mut ed, "p", HELLO).unwrap();
    h.reload(&mut ed, "p", HELLO).unwrap();
    h.collect();
    let memory = h.used_memory();
    let slots = ed.registry_slots();
    for n in 0..1000 {
        h.reload(
            &mut ed,
            "p",
            &HELLO.replace("hello 1", &format!("hello {n}")),
        )
        .unwrap();
    }
    h.collect();
    assert_eq!(ed.registry_slots(), slots);
    let grown = h.used_memory().abs_diff(memory);
    assert!(grown <= 64 * 1024, "VM memory moved {grown} bytes");
    ed.run_named("hello", &Context::default());
    assert_eq!(ed.message(), "hello 999");
}

#[test]
fn effects_noted_while_loading_are_returned_by_load() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let fx = h
        .load(
            &mut ed,
            "p",
            r#"
            local ed = ...
            ed:notify("loading")
            ed:command("quiet", "", function() end)
            "#,
        )
        .unwrap();
    assert!(fx.message, "{fx:?}");
    let fx = ed.run_named("quiet", &Context::default());
    assert!(
        !fx.message,
        "the load's message is not the command's: {fx:?}"
    );
}

#[test]
fn plugin_list_names_the_loaded_plugins() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let files = Files::new(&[]);
    user(&mut h, &mut ed, PluginOp::List, &files);
    assert_eq!(ed.message(), "no plugins loaded");
    h.load_init(&mut ed, Path::new("init.luau"), "local ed = ...")
        .unwrap();
    h.load(&mut ed, "lines", HELLO).unwrap();
    user(&mut h, &mut ed, PluginOp::List, &files);
    assert_eq!(ed.message(), "plugins: init, lines");
}

#[test]
fn unloading_an_unknown_name_says_so() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    user(
        &mut h,
        &mut ed,
        PluginOp::Unload {
            name: "nope".into(),
        },
        &Files::new(&[]),
    );
    assert_eq!(ed.message(), "no plugin \"nope\"");
}

#[test]
fn a_missing_file_is_reported() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    user(
        &mut h,
        &mut ed,
        PluginOp::Load {
            path: "gone.luau".into(),
        },
        &Files::new(&[]),
    );
    assert_eq!(ed.message(), "plugin-load gone.luau: not found");
}

/// Owner review of 12c (C2): reloading a plugin keeps its keys' place
/// among other plugins'.
#[test]
fn a_reload_keeps_the_plugins_key_precedence() {
    let (mut ed, _) = editor("abc");
    let mut h = Host::new(Limits::default()).unwrap();
    let binds = |word: &str| {
        format!(
            r#"local ed = ...
            ed:command("{word}-q", "", function(ed) ed:notify("{word}") end)
            ed:bind("normal", {{ Q = "{word}-q" }})"#
        )
    };
    h.load(&mut ed, "older", &binds("older")).unwrap();
    h.load(&mut ed, "newer", &binds("newer")).unwrap();
    press(&mut ed, "Q");
    assert_eq!(ed.message(), "newer");
    h.reload(&mut ed, "older", &binds("older")).unwrap();
    press(&mut ed, "Q");
    assert_eq!(
        ed.message(),
        "newer",
        "the reload did not take the key over"
    );
}

/// Owner review of 12c (C9): a grant for the file a plugin was loaded
/// from applies; the host reports the file.
#[test]
fn a_plugin_loaded_from_its_granted_file_may_save() {
    let (mut ed, _) = editor("abc");
    let doc = ed.open(Text::from("x"), Some("/w/x.txt".into()));
    let v = ed.open_view(doc).unwrap();
    ed.set_focus(v).unwrap();
    ed.apply_config(
        Owner::CONFIG,
        "config.toml",
        "[plugins.p]\npath = \"/cfg/p.luau\"\nallow = [\"save\"]\n",
    );
    let mut h = Host::new(Limits::default()).unwrap();
    let files = Files::new(&[(
        "/cfg/p.luau",
        r#"local ed = ... ed:command("p-save", "", function(ed) ed:run("save") end)"#,
    )]);
    user(
        &mut h,
        &mut ed,
        PluginOp::Load {
            path: "/cfg/p.luau".into(),
        },
        &files,
    );
    ed.take_requests();
    ed.run_named("p-save", &Context::default());
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Save { .. })),
        "{}",
        ed.message()
    );
}
