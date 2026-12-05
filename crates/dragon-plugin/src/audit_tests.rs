//! The owner's audit of 2026-11-29 (its codebase audit page): the
//! plugin host's part of the fixes.

use dragon_core::{Editor, Text, ViewId};

use super::*;

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn host() -> Host {
    Host::new(Limits::default()).unwrap()
}

/// `:plugin-load` of a path without a file stem named the plugin "".
#[test]
fn a_plugin_needs_a_name() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    for name in ["", " ", "\t"] {
        let e = h.load(&mut ed, name, "local ed = ...").unwrap_err();
        assert!(
            matches!(&e, PluginError::Load(m) if m.contains("name")),
            "{name:?}: {e}"
        );
    }
    assert_eq!(h.names().count(), 0);
}

/// A plugin mode that binds no way out left the user in it until the
/// recovery key unloaded every plugin. `esc` the mode leaves unbound
/// returns to normal mode; one it binds runs as bound.
#[test]
fn esc_leaves_a_plugin_mode_that_does_not_bind_it() {
    let (mut ed, v) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "trap",
        r#"local ed = ...
        ed:mode("trap", {})
        ed:mode("kept", {})
        ed:command("stay", "", function(ed) ed:notify("stayed") end)
        ed:bind("kept", { esc = "stay" })
        ed:command("enter", "", function(ed, arg) ed:set_mode(ed:focus(), arg) end)"#,
    )
    .unwrap();
    let press = |ed: &mut Editor, keys: &str| {
        for k in dragon_core::parse_sequence(keys).unwrap() {
            ed.handle(&dragon_core::Event::Key(k));
        }
    };
    ed.run_named(
        "enter",
        &dragon_core::Context {
            arg: Some("trap"),
            ..Default::default()
        },
    );
    assert_eq!(ed.modes().name_of(ed.view(v).unwrap().mode()), Some("trap"));
    press(&mut ed, "esc");
    assert_eq!(ed.view(v).unwrap().mode(), dragon_core::ModeId::NORMAL);
    ed.run_named(
        "enter",
        &dragon_core::Context {
            arg: Some("kept"),
            ..Default::default()
        },
    );
    press(&mut ed, "esc");
    assert_eq!(ed.modes().name_of(ed.view(v).unwrap().mode()), Some("kept"));
    assert_eq!(ed.message(), "stayed");
}

/// A refusal inside a plugin's entry sets the message; the entry reports
/// it, so the frontend draws it now, not at the next unrelated redraw.
#[test]
fn a_refusal_inside_a_plugin_command_is_reported() {
    let (mut ed, _) = editor("abc");
    let mut h = host();
    h.load(
        &mut ed,
        "p",
        r#"local ed = ...
        ed:command("t", "", function(ed) ed:run("open", "/nonexistent/x") end)"#,
    )
    .unwrap();
    let fx = ed.run_named("t", &dragon_core::Context::default());
    assert!(
        ed.message().contains("may not open files"),
        "{}",
        ed.message()
    );
    assert!(fx.message, "the message change is reported");
}
