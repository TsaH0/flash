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
fn a_plugin_may_save_a_document_to_its_own_path() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("save", &arg("/w/a.txt")));
    assert_eq!(saves(&mut ed), [PathBuf::from("/w/a.txt")]);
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
fn a_plugin_key_without_an_argument_runs_as_the_user() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.bind_keys(p, ModeId::NORMAL, &[("Q", "yank-to-clipboard")])
        .unwrap();
    press(&mut ed, "Q");
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Clipboard { .. })),
        "the user chose the key; the command takes nothing from the plugin"
    );
}
