use std::fs;
use std::path::PathBuf;

use dragon_core::{Event, KeyCode, KeyEvent, Modifiers, Text};

use super::*;

fn key(c: char, modifiers: Modifiers) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(c), modifiers))
}

/// Runs every pending request; returns what was written to the terminal.
fn run_requests(ed: &mut Editor) -> Vec<u8> {
    let mut out = Vec::new();
    for r in ed.take_requests() {
        execute(ed, r, &mut out, &Settings::default()).unwrap();
    }
    out
}

#[test]
fn save_open_and_conflict_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("a.txt");
    fs::write(&path, "\u{feff}one\r\n").unwrap();
    let mut ed = Editor::new(40, 10);
    ed.opened(path.clone(), file::load(&path));
    let view = ed.focus().unwrap();
    let doc = ed.view(view).unwrap().doc();
    assert!(ed.document(doc).unwrap().bom());
    // Views start in normal mode: `i` to insert. Saving is the `save`
    // command (`:w`); insert C-s is Helix's undo checkpoint (Stage 11b-1).
    ed.handle(&key('i', Modifiers::NONE));
    ed.handle(&key('x', Modifiers::NONE));
    ed.run_named("save", &dragon_core::Context::default());
    run_requests(&mut ed);
    assert_eq!(fs::read(&path).unwrap(), "\u{feff}xone\r\n".as_bytes());
    assert!(!ed.document(doc).unwrap().is_modified());
    // Someone else edits; our save asks; 'y' overwrites.
    fs::write(&path, "theirs").unwrap();
    ed.handle(&key('y', Modifiers::NONE));
    ed.run_named("save", &dragon_core::Context::default());
    run_requests(&mut ed);
    assert_eq!(fs::read_to_string(&path).unwrap(), "theirs");
    assert!(ed.prompt().is_some(), "{}", ed.message());
    ed.handle(&key('y', Modifiers::NONE));
    run_requests(&mut ed);
    assert_eq!(fs::read(&path).unwrap(), "\u{feff}xyone\r\n".as_bytes());
    assert!(ed.message().starts_with("saved"), "{}", ed.message());
}

#[test]
fn save_as_to_an_existing_file_is_a_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let taken = dir.path().join("taken.txt");
    fs::write(&taken, "keep").unwrap();
    let mut ed = Editor::new(40, 10);
    let doc = ed.open(Text::from("new"), None);
    ed.open_view(doc).unwrap();
    ed.run_named("save", &dragon_core::Context::default());
    ed.handle(&Event::Paste {
        text: taken.display().to_string(),
    });
    ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Enter)));
    run_requests(&mut ed);
    assert_eq!(fs::read_to_string(&taken).unwrap(), "keep");
    assert!(ed.prompt().unwrap().label().contains("changed on disk"));
}

#[test]
fn open_errors_are_messages() {
    let dir = tempfile::tempdir().unwrap();
    let bin = dir.path().join("bin");
    fs::write(&bin, b"\xff").unwrap();
    let mut ed = Editor::new(40, 10);
    let fx = execute(
        &mut ed,
        Request::Open {
            path: bin,
            target: dragon_core::OpenTarget::default(),
        },
        &mut Vec::new(),
        &Settings::default(),
    )
    .unwrap();
    assert!(matches!(fx, Outcome::Done(e) if e.message));
    assert!(ed.message().contains("UTF-8"));
    assert_eq!(ed.documents().count(), 0);
    execute(
        &mut ed,
        Request::Open {
            path: PathBuf::from(dir.path()),
            target: dragon_core::OpenTarget::default(),
        },
        &mut Vec::new(),
        &Settings::default(),
    )
    .unwrap();
    assert!(ed.message().contains("not a regular file"));
}

#[test]
fn clipboard_writes_osc52_or_reports_size() {
    let mut ed = Editor::new(40, 10);
    let mut out = Vec::new();
    execute(
        &mut ed,
        Request::Clipboard { text: "hi".into() },
        &mut out,
        &Settings::default(),
    )
    .unwrap();
    assert_eq!(out, b"\x1b]52;c;aGk=\x07");
    let big = "x".repeat(osc52::MAX_TEXT + 1);
    let mut out = Vec::new();
    execute(
        &mut ed,
        Request::Clipboard { text: big },
        &mut out,
        &Settings::default(),
    )
    .unwrap();
    assert!(out.is_empty());
    assert!(ed.message().contains("too large"));
    assert_eq!(
        execute(&mut ed, Request::Suspend, &mut out, &Settings::default()).unwrap(),
        Outcome::Suspend
    );
}

#[test]
fn list_dirs_names_subdirectories_and_links_to_them_sorted() {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path();
    fs::create_dir(d.join("b")).unwrap();
    fs::create_dir(d.join("a")).unwrap();
    fs::create_dir(d.join(".hidden")).unwrap();
    fs::write(d.join("file"), "").unwrap();
    std::os::unix::fs::symlink(d.join("a"), d.join("to-a")).unwrap();
    std::os::unix::fs::symlink(d.join("file"), d.join("to-file")).unwrap();
    std::os::unix::fs::symlink(d.join("gone"), d.join("dangling")).unwrap();
    // Hidden ones too: the editor shows them once a `.` is typed.
    assert_eq!(list_dirs(d), [".hidden", "a", "b", "to-a"]);
    assert_eq!(list_dirs(&d.join("missing")), Vec::<String>::new());
    assert_eq!(list_dirs(&d.join("file")), Vec::<String>::new());
}

#[test]
fn change_dir_refuses_what_is_not_a_directory() {
    // Only failures here: a success would move every test's directory.
    let dir = tempfile::tempdir().unwrap();
    fs::write(dir.path().join("file"), "").unwrap();
    let before = env::current_dir().unwrap();
    let e = change_dir(&dir.path().join("file")).unwrap_err();
    assert!(e.ends_with("file: not a directory"), "{e}");
    let e = change_dir(&dir.path().join("missing")).unwrap_err();
    assert!(e.contains("missing: "), "{e}");
    assert_eq!(env::current_dir().unwrap(), before);
}

#[test]
fn a_listing_answers_the_cd_line_it_was_asked_for() {
    let dir = tempfile::tempdir().unwrap();
    let top = fs::canonicalize(dir.path()).unwrap();
    fs::create_dir(top.join("src")).unwrap();
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some(top.clone()));
    let doc = ed.open(Text::from(""), None);
    ed.open_view(doc).unwrap();
    for c in ":cd ".chars() {
        ed.handle(&key(c, Modifiers::NONE));
    }
    run_requests(&mut ed);
    let labels: Vec<String> = ed
        .command_suggestions()
        .0
        .into_iter()
        .map(|s| s.label)
        .collect();
    assert_eq!(labels, ["src/"]);
}
