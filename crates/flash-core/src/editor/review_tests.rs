//! The owner's reviews of 12c (2026-11-29): the core's part of the fixes.

use super::*;
use crate::{Event, Text, parse_sequence};

fn editor() -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), Some("/w/a.txt".into()));
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn says(word: &'static str) -> impl Fn(&mut Editor, &Context<'_>) -> Effects + 'static {
    move |ed: &mut Editor, _: &Context<'_>| ed.notify(word)
}

fn grant(ed: &mut Editor, toml: &str) -> Vec<ConfigError> {
    ed.apply_config(Owner::CONFIG, "config.toml", toml)
}

fn saves(ed: &mut Editor) -> usize {
    ed.take_requests()
        .iter()
        .filter(|r| matches!(r, Request::Save { .. }))
        .count()
}

// ---- C9, C7: grants are bound to an approved source, hints are TOML ----

#[test]
fn grants_follow_the_approved_source_path() {
    let (mut ed, _) = editor();
    assert!(
        grant(
            &mut ed,
            "[plugins.p]\npath = \"/cfg/p.luau\"\nallow = [\"save\"]\n"
        )
        .is_empty()
    );
    let p = ed.new_owner("p").unwrap();
    ed.set_plugin_source(p, "/cfg/p.luau");
    ed.acting_as(p, |ed| ed.run_named("save", &Context::default()));
    assert_eq!(saves(&mut ed), 1, "the approved file");
    ed.remove_owner(p);
    let other = ed.new_owner("p").unwrap();
    ed.set_plugin_source(other, "/tmp/p.luau");
    ed.acting_as(other, |ed| ed.run_named("save", &Context::default()));
    assert_eq!(saves(&mut ed), 0, "same name, another file");
}

#[test]
fn a_grant_names_its_file() {
    let (mut ed, _) = editor();
    let errors = grant(&mut ed, "[plugins.p]\nallow = [\"save\"]\n");
    assert_eq!(errors.len(), 1, "{errors:?}");
}

#[test]
fn a_grant_hint_is_valid_toml_for_any_plugin_name() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("format.rust").unwrap();
    ed.set_plugin_source(p, "/cfg/format.rust.luau");
    ed.acting_as(p, |ed| ed.run_named("save", &Context::default()));
    let message = ed.message().to_owned();
    let hint = message
        .split_once("config.toml: ")
        .map(|(_, h)| h)
        .unwrap_or_else(|| panic!("{message}"));
    let toml = hint
        .replace(" path = ", "\npath = ")
        .replace(" allow = ", "\nallow = ");
    assert!(grant(&mut ed, &toml).is_empty(), "{toml}");
    ed.acting_as(p, |ed| ed.run_named("save", &Context::default()));
    assert_eq!(saves(&mut ed), 1, "the hint grants it: {toml}");
}

#[test]
fn a_plugin_loaded_without_a_file_cannot_be_granted() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("save", &Context::default()));
    assert!(
        ed.message().contains("loaded without a file"),
        "{}",
        ed.message()
    );
}

// ---- C3: one key spelled twice in one layer ----

#[test]
fn a_layer_with_two_spellings_of_one_key_is_refused() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let result = ed.bind_keys(p, ModeId::NORMAL, &[("F1", "undo"), ("F01", "redo")]);
    assert!(matches!(result, Err(BindError::Duplicate(_))), "{result:?}");
}

// ---- C5: a removed mode's name ----

#[test]
fn a_removed_modes_name_is_still_known() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let m = ed
        .register_mode("pm", p, ModeFlags::default(), CursorShape::Block)
        .unwrap();
    ed.remove_owner(p);
    assert!(ed.modes().info(m).is_none());
    assert_eq!(ed.modes().name_of(m), Some("pm"));
}

// ---- C2: a reloaded plugin keeps its keys' precedence ----

#[test]
fn a_successor_owner_keeps_its_predecessors_key_rank() {
    let (mut ed, _) = editor();
    let older = ed.new_owner("older").unwrap();
    ed.register_command("older-q", older, "", says("older"))
        .unwrap();
    ed.bind_keys(older, ModeId::NORMAL, &[("Q", "older-q")])
        .unwrap();
    let newer = ed.new_owner("newer").unwrap();
    ed.register_command("newer-q", newer, "", says("newer"))
        .unwrap();
    ed.bind_keys(newer, ModeId::NORMAL, &[("Q", "newer-q")])
        .unwrap();
    press(&mut ed, "Q");
    assert_eq!(ed.message(), "newer");
    // `older` reloads: a new owner, in its predecessor's place.
    let again = ed.new_owner_succeeding("older", older).unwrap();
    ed.remove_owner(older);
    ed.register_command("older-q", again, "", says("older"))
        .unwrap();
    ed.bind_keys(again, ModeId::NORMAL, &[("Q", "older-q")])
        .unwrap();
    press(&mut ed, "Q");
    assert_eq!(
        ed.message(),
        "newer",
        "the reload did not take the key over"
    );
}

// ---- A3: recovery ----

#[test]
fn lifecycle_commands_cannot_be_overridden() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    for name in [
        "plugin-unload",
        "plugin-load",
        "plugin-reload",
        "plugin-list",
        "plugin-recover",
        "config-reload",
        "command-line",
        "quit",
        "quit-force",
    ] {
        assert_eq!(
            ed.override_command(name, p, "", says("mine")).map(drop),
            Err(CommandError::Reserved(name.into())),
            "{name}"
        );
    }
}

#[test]
fn the_recovery_key_unloads_every_plugin_past_their_keys_and_modes() {
    let (mut ed, v) = editor();
    let p = ed.new_owner("p").unwrap();
    let trap = ed
        .register_mode("trap", p, ModeFlags::default(), CursorShape::Block)
        .unwrap();
    ed.register_command("p-swallow", p, "", says("swallowed"))
        .unwrap();
    for mode in [ModeId::NORMAL, trap] {
        ed.bind_keys(p, mode, &[("C-A-p", "p-swallow"), (":", "p-swallow")])
            .unwrap();
    }
    ed.set_mode(v, trap);
    ed.take_requests();
    press(&mut ed, "C-A-p");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(ed.commands().id("p-swallow"), None, "p is gone");
    assert!(ed.take_requests().contains(&Request::Plugin {
        by: Owner::BUILTIN,
        op: PluginOp::Unload { name: "p".into() },
    }));
    assert!(
        ed.message().contains("plugins unloaded"),
        "{}",
        ed.message()
    );
}

#[test]
fn the_recovery_key_is_an_option_only_the_user_sets() {
    let (mut ed, _) = editor();
    ed.set_option_text(Scope::Global, "plugin-recovery-key", "F12")
        .unwrap();
    let p = ed.new_owner("p").unwrap();
    assert!(
        ed.acting_as(p, |ed| ed.set_option_text(
            Scope::Global,
            "plugin-recovery-key",
            "x"
        ))
        .is_err()
    );
    ed.register_command("p-x", p, "", says("x")).unwrap();
    press(&mut ed, "F12");
    assert_eq!(ed.commands().id("p-x"), None);
}

// ---- A2: limits are the user's ----

#[test]
fn plugins_cannot_change_their_limits() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    for name in ["plugin-memory-mib", "plugin-command-ms", "plugin-hook-ms"] {
        let set = ed.acting_as(p, |ed| ed.set_option_text(Scope::Global, name, "7"));
        assert!(
            matches!(set, Err(OptionError::UserOnly(_))),
            "{name}: {set:?}"
        );
        let id = ed.options().id(name).unwrap();
        let unset = ed.acting_as(p, |ed| ed.unset_option(Scope::Global, id));
        assert!(matches!(unset, Err(OptionError::UserOnly(_))), "{name}");
        assert!(
            ed.set_option_text(Scope::Global, name, "7").is_ok(),
            "the user can"
        );
    }
}
