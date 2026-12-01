//! What a plugin's code may ask of the frontend (Stage 12c final review):
//! no writing to other paths, no opening files, no system clipboard; a
//! plugin's key binding that carries an argument runs as the plugin.

use std::path::PathBuf;

use super::*;
use crate::{Event, Text, parse_sequence};

fn editor() -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), Some("/w/a.txt".into()));
    let view = ed.open_view(doc).unwrap();
    (ed, doc, view)
}

fn arg(a: &str) -> Context<'_> {
    Context {
        arg: Some(a),
        ..Context::default()
    }
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

/// The user's config granting plugin `name` (loaded from
/// `/cfg/<name>.luau`) `capability`; its errors.
fn grant(ed: &mut Editor, name: &str, capability: &str) -> Vec<ConfigError> {
    ed.apply_config(
        Owner::CONFIG,
        "config.toml",
        &format!("[plugins.{name}]\npath = \"/cfg/{name}.luau\"\nallow = [\"{capability}\"]\n"),
    )
}

/// A plugin `name`, loaded from `/cfg/<name>.luau`.
fn plugin(ed: &mut Editor, name: &str) -> Owner {
    let p = ed.new_owner(name).unwrap();
    ed.set_plugin_source(p, &format!("/cfg/{name}.luau"));
    p
}

fn saves(ed: &mut Editor) -> Vec<PathBuf> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Save { path, .. } => Some(path),
            _ => None,
        })
        .collect()
}

#[test]
fn a_plugin_saves_its_own_file_only_when_granted() {
    let (mut ed, _, _) = editor();
    let p = plugin(&mut ed, "p");
    ed.acting_as(p, |ed| ed.run_named("save", &arg("/w/a.txt")));
    assert_eq!(saves(&mut ed), Vec::<PathBuf>::new());
    assert_eq!(
        ed.message(),
        "plugin p may not save files; to allow it, add to config.toml: [plugins.p] path = \"/cfg/p.luau\" allow = [\"save\"]"
    );
    assert!(grant(&mut ed, "p", "save").is_empty());
    ed.acting_as(p, |ed| ed.run_named("save", &arg("/w/a.txt")));
    assert_eq!(saves(&mut ed), [PathBuf::from("/w/a.txt")]);
}

#[test]
fn a_plugin_runs_shell_commands_only_when_granted() {
    let (mut ed, _, _) = editor();
    let p = plugin(&mut ed, "p");
    // A plugin reaches a compile through `recompile` or the prompt; both
    // go through `compile_command`'s path.
    ed.acting_as(p, |ed| ed.compile_command("make"));
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Compile(_)))
    );
    assert_eq!(
        ed.message(),
        "plugin p may not run shell commands; to allow it, add to config.toml: [plugins.p] path = \"/cfg/p.luau\" allow = [\"shell\"]"
    );
    assert!(grant(&mut ed, "p", "shell").is_empty());
    ed.acting_as(p, |ed| ed.compile_command("make"));
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Compile(_)))
    );
}

#[test]
fn only_the_users_config_grants_and_unknown_capabilities_are_reported() {
    let (mut ed, _, _) = editor();
    let errors = ed.apply_config(
        Owner::DEFAULTS,
        "defaults",
        "[plugins.p]\npath = \"/cfg/p.luau\"\nallow = [\"save\"]\n",
    );
    assert_eq!(errors.len(), 1, "{errors:?}");
    let errors = grant(&mut ed, "p", "network");
    assert_eq!(errors.len(), 1, "{errors:?}");
    let p = plugin(&mut ed, "p");
    ed.acting_as(p, |ed| ed.run_named("save", &arg("/w/a.txt")));
    assert_eq!(saves(&mut ed), Vec::<PathBuf>::new(), "nothing was granted");
}

#[test]
fn a_plugin_cannot_save_elsewhere() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("save", &arg("/home/u/.bashrc")));
    assert_eq!(saves(&mut ed), Vec::<PathBuf>::new());
    assert_eq!(ed.message(), "plugin p may not write other files");
}

#[test]
fn a_plugin_cannot_open_files() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("open", &arg("/etc/passwd")));
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Open { .. })),
    );
    assert_eq!(ed.message(), "plugin p may not open files");
}

#[test]
fn a_plugin_cannot_use_the_system_clipboard() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| {
        ed.run_named("yank-to-clipboard", &Context::default())
    });
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Clipboard { .. })),
    );
    assert_eq!(ed.message(), "plugin p may not use the system clipboard");
}

/// Reading is refused too: what another program copied is not a plugin's
/// to see without the grant.
#[test]
fn a_plugin_cannot_read_the_system_clipboard() {
    let (mut ed, _, v) = editor();
    ed.set_clipboard_reader(Some(std::sync::Arc::new(|| Ok("secret".to_owned()))));
    let p = ed.new_owner("p").unwrap();
    let read = ed.acting_as(p, |ed| ed.read_register('+', v));
    assert_eq!(read, Err(RegisterError::PluginClipboard("p".to_owned())));
    assert_eq!(
        ed.read_register('+', v),
        Ok(vec!["secret".to_owned()]),
        "the user can"
    );
    assert_eq!(grant(&mut ed, "q", "clipboard"), []);
    let p = plugin(&mut ed, "q");
    let read = ed.acting_as(p, |ed| ed.read_register('*', v));
    assert_eq!(read, Ok(vec!["secret".to_owned()]), "a grant allows it");
}

#[test]
fn the_user_still_can() {
    let (mut ed, _, _) = editor();
    ed.run_named("save", &arg("/elsewhere.txt"));
    ed.run_named("open", &arg("/etc/hosts"));
    ed.run_named("yank-to-clipboard", &Context::default());
    let requests = ed.take_requests();
    assert!(requests.iter().any(|r| matches!(r, Request::Save { .. })));
    assert!(requests.iter().any(|r| matches!(r, Request::Open { .. })));
    assert!(
        requests
            .iter()
            .any(|r| matches!(r, Request::Clipboard { .. }))
    );
}

#[test]
fn a_plugin_key_with_an_argument_runs_as_the_plugin() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.bind_keys(p, ModeId::NORMAL, &[("Q", "open /etc/passwd")])
        .unwrap();
    press(&mut ed, "Q");
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Open { .. })),
        "the user's key press does not lend the plugin's argument the user's rights"
    );
    assert_eq!(ed.message(), "plugin p may not open files");
}

#[test]
fn a_plugin_key_without_an_argument_runs_as_the_plugin_too() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.bind_keys(p, ModeId::NORMAL, &[("Q", "yank-to-clipboard")])
        .unwrap();
    press(&mut ed, "Q");
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Clipboard { .. })),
        "a plugin's layer runs with the plugin's rights"
    );
    assert_eq!(ed.message(), "plugin p may not use the system clipboard");
}

#[test]
fn a_clipboard_grant_lets_a_plugin_use_the_system_clipboard() {
    let (mut ed, _, _) = editor();
    assert_eq!(grant(&mut ed, "p", "clipboard"), []);
    let p = plugin(&mut ed, "p");
    ed.acting_as(p, |ed| {
        ed.run_named("yank-to-clipboard", &Context::default())
    });
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Clipboard { .. })),
        "{}",
        ed.message()
    );
}
