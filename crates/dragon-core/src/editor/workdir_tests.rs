//! `:cd` and `:pwd` (owner 2026-12-02): Dragon's working directory,
//! changed from the command line with directory suggestions.

use std::path::{Path, PathBuf};

use super::*;
use crate::{Event, Text, parse_sequence};

/// An editor in `/w` (home `/h`) showing `a.txt`, opened by a relative
/// path as `dragon a.txt` would.
fn editor() -> Editor {
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some("/w".into()));
    ed.set_home_dir(Some("/h".into()));
    let doc = ed.open(Text::from("abc"), Some("a.txt".into()));
    ed.open_view(doc).unwrap();
    ed
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn typed(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Char(c))));
    }
}

fn input(ed: &Editor) -> String {
    ed.prompt()
        .map(|p| p.input().to_owned())
        .unwrap_or_default()
}

fn labels(ed: &Editor) -> Vec<String> {
    ed.command_suggestions()
        .0
        .into_iter()
        .map(|s| s.label)
        .collect()
}

/// The directories asked to change to since the last call.
fn changes(ed: &mut Editor) -> Vec<PathBuf> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::ChangeDir { path } => Some(path),
            _ => None,
        })
        .collect()
}

/// The directories asked to be listed since the last call.
fn listings(ed: &mut Editor) -> Vec<PathBuf> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::ListDir { dir } => Some(dir),
            _ => None,
        })
        .collect()
}

fn doc_path(ed: &Editor) -> PathBuf {
    let v = ed.focus.unwrap();
    let doc = ed.view(v).unwrap().doc();
    ed.document(doc).unwrap().path().unwrap().to_owned()
}

#[test]
fn cd_resolves_its_argument_against_the_working_and_home_directories() {
    let mut ed = editor();
    for (line, want) in [
        ("cd src", "/w/src"),
        ("cd ../x", "/w/../x"),
        ("cd ~/proj", "/h/proj"),
        ("cd ~", "/h"),
        ("cd", "/h"),
        ("cd /abs/dir", "/abs/dir"),
        ("change-current-directory src", "/w/src"),
    ] {
        ed.command_line(line);
        assert_eq!(changes(&mut ed), [PathBuf::from(want)], "{line}");
    }
    assert_eq!(
        ed.working_dir(),
        Some(Path::new("/w")),
        "not until it is done"
    );
}

#[test]
fn a_change_moves_the_working_dir_and_leaves_open_documents_where_they_are() {
    let mut ed = editor();
    ed.command_line("cd /other");
    assert_eq!(changes(&mut ed), [PathBuf::from("/other")]);
    // Absolute before the frontend changes directory, so a save asked in
    // between still writes the file that was open.
    assert_eq!(doc_path(&ed), Path::new("/w/a.txt"));
    ed.dir_changed(Ok("/other".into()));
    assert_eq!(ed.working_dir(), Some(Path::new("/other")));
    assert_eq!(doc_path(&ed), Path::new("/w/a.txt"));
    assert!(ed.message().contains("/other"), "{}", ed.message());
}

#[test]
fn a_document_opened_relative_while_the_change_ran_belongs_to_the_old_dir() {
    // The I/O worker runs in order: an open asked before the change
    // loaded from the old directory and completes before it.
    let mut ed = editor();
    ed.command_line("cd /other");
    changes(&mut ed);
    let doc = ed.open(Text::from("b"), Some("b.txt".into()));
    ed.dir_changed(Ok("/other".into()));
    assert_eq!(
        ed.document(doc).unwrap().path(),
        Some(Path::new("/w/b.txt"))
    );
}

#[test]
fn cd_dash_goes_back_to_the_previous_directory() {
    let mut ed = editor();
    ed.command_line("cd -");
    assert_eq!(changes(&mut ed), Vec::<PathBuf>::new());
    assert!(ed.message().contains("no previous"), "{}", ed.message());
    ed.command_line("cd /other");
    changes(&mut ed);
    ed.dir_changed(Ok("/other".into()));
    ed.command_line("cd -");
    assert_eq!(changes(&mut ed), [PathBuf::from("/w")]);
}

#[test]
fn a_failed_change_keeps_the_directory_and_says_why() {
    let mut ed = editor();
    ed.command_line("cd nope");
    changes(&mut ed);
    ed.dir_changed(Err("/w/nope: No such file or directory".into()));
    assert_eq!(ed.working_dir(), Some(Path::new("/w")));
    assert!(ed.message().contains("No such file"), "{}", ed.message());
    // Nothing to go back to.
    ed.command_line("cd -");
    assert_eq!(changes(&mut ed), Vec::<PathBuf>::new());
}

#[test]
fn cd_waits_for_a_running_save() {
    let mut ed = editor();
    ed.command_line("w");
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Save { .. }))
    );
    ed.command_line("cd /other");
    assert_eq!(changes(&mut ed), Vec::<PathBuf>::new());
    assert!(ed.message().contains("save"), "{}", ed.message());
    assert_eq!(doc_path(&ed), Path::new("a.txt"), "untouched");
}

#[test]
fn pwd_shows_the_working_directory() {
    let mut ed = editor();
    ed.command_line("pwd");
    assert_eq!(ed.message(), "/w");
    ed.set_working_dir(Some("/h/proj".into()));
    ed.command_line("show-directory");
    assert_eq!(ed.message(), "~/proj");
}

#[test]
fn cd_and_pwd_are_suggested_as_command_line_names() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "cd");
    let list = ed.command_suggestions().0;
    assert_eq!(list[0].label, "cd");
    assert_eq!(list[0].insert, "cd ", "it takes a directory");
    press(&mut ed, "esc");
    press(&mut ed, ":");
    typed(&mut ed, "pw");
    assert_eq!(labels(&ed)[0], "pwd");
}

#[test]
fn cd_suggests_the_directories_of_what_was_typed() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "cd ");
    assert_eq!(listings(&mut ed), [PathBuf::from("/w")]);
    assert_eq!(labels(&ed), Vec::<String>::new(), "not listed yet");
    ed.dir_listed(
        "/w".into(),
        vec!["src".into(), "docs".into(), ".git".into()],
    );
    // Hidden ones only when a dot is typed.
    assert_eq!(labels(&ed), ["docs/", "src/"]);
    typed(&mut ed, "s");
    assert_eq!(
        listings(&mut ed),
        Vec::<PathBuf>::new(),
        "the same directory"
    );
    // Matched as command names are: a prefix first, then inside a name.
    assert_eq!(labels(&ed), ["src/", "docs/"]);
    press(&mut ed, "backspace");
    typed(&mut ed, ".");
    assert_eq!(labels(&ed), [".git/"]);
    let list = ed.command_suggestions().0;
    assert_eq!(list[0].insert, "cd .git/");
    assert_eq!(list[0].kind, SuggestionKind::Directory);
}

#[test]
fn tab_into_a_lone_directory_lists_what_is_in_it() {
    // As Emacs' C-x C-f: Tab completes a directory, and Tab again goes on
    // inside it.
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "cd sr");
    listings(&mut ed);
    ed.dir_listed("/w".into(), vec!["src".into(), "docs".into()]);
    press(&mut ed, "tab");
    assert_eq!(input(&ed), "cd src/");
    assert_eq!(listings(&mut ed), [PathBuf::from("/w/src")]);
    ed.dir_listed("/w/src".into(), vec!["deep".into()]);
    assert_eq!(labels(&ed), ["deep/"]);
    press(&mut ed, "tab");
    assert_eq!(input(&ed), "cd src/deep/");
    // Enter changes to it.
    listings(&mut ed);
    press(&mut ed, "ret");
    assert_eq!(changes(&mut ed), [PathBuf::from("/w/src/deep")]);
}

#[test]
fn tab_with_several_matches_cycles_as_for_commands() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "cd ");
    listings(&mut ed);
    ed.dir_listed("/w".into(), vec!["a".into(), "b".into()]);
    press(&mut ed, "tab");
    assert_eq!(input(&ed), "cd a/");
    press(&mut ed, "tab");
    assert_eq!(input(&ed), "cd b/");
    assert_eq!(labels(&ed), ["a/", "b/"], "the list stays while cycling");
}

#[test]
fn home_and_absolute_directories_are_listed_too() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "cd ~/");
    // Typed a key at a time: `cd ` listed the working directory first.
    assert_eq!(
        listings(&mut ed),
        [PathBuf::from("/w"), PathBuf::from("/h")]
    );
    ed.dir_listed("/h".into(), vec!["Documents".into()]);
    typed(&mut ed, "doc");
    assert_eq!(labels(&ed), ["Documents/"], "case is ignored");
    assert_eq!(ed.command_suggestions().0[0].insert, "cd ~/Documents/");
    press(&mut ed, "esc");
    press(&mut ed, ":");
    typed(&mut ed, "cd /etc/");
    assert_eq!(listings(&mut ed).last(), Some(&PathBuf::from("/etc")));
}

#[test]
fn a_listing_no_longer_wanted_is_dropped() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "cd ~/");
    listings(&mut ed);
    press(&mut ed, "backspace backspace");
    typed(&mut ed, "/");
    assert_eq!(listings(&mut ed).last(), Some(&PathBuf::from("/")));
    // The home directory's listing, answered late, is not shown for `/`.
    ed.dir_listed("/h".into(), vec!["Documents".into()]);
    assert_eq!(labels(&ed), Vec::<String>::new());
    ed.dir_listed("/".into(), vec!["etc".into()]);
    assert_eq!(labels(&ed), ["etc/"]);
}

#[test]
fn other_command_lines_list_nothing() {
    let mut ed = editor();
    press(&mut ed, ":");
    typed(&mut ed, "set ");
    assert_eq!(listings(&mut ed), Vec::<PathBuf>::new());
    typed(&mut ed, "x");
    press(&mut ed, "esc");
    press(&mut ed, "/");
    typed(&mut ed, "cd ");
    assert_eq!(listings(&mut ed), Vec::<PathBuf>::new(), "a search");
}

#[test]
fn a_plugin_cannot_change_the_working_directory() {
    // Its `fs.read:.` grants would move with it.
    let mut ed = editor();
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| {
        ed.run_named(
            "change-current-directory",
            &Context {
                arg: Some("/"),
                ..Context::default()
            },
        )
    });
    assert_eq!(changes(&mut ed), Vec::<PathBuf>::new());
    assert_eq!(
        ed.message(),
        "plugin p may not change the working directory"
    );
}

/// The paths of the server attachments asked since the last call, and
/// whether a detach was asked.
fn attaches(ed: &mut Editor) -> (Vec<PathBuf>, bool) {
    let mut paths = Vec::new();
    let mut detached = false;
    for r in ed.take_requests() {
        match r {
            Request::LspAttach { path, .. } => paths.push(path),
            Request::LspDetach { .. } => detached = true,
            _ => {}
        }
    }
    (paths, detached)
}

#[test]
fn a_relative_document_attaches_by_the_editors_directory_and_cd_keeps_it_attached() {
    // Review of DECISIONS 170: the server resolved a relative path
    // against the process's directory, which a `:cd` finishing on the
    // worker may already have moved; and once `:cd` anchored the
    // document's path, any re-check saw a "new" path and reattached
    // (diagnostics cleared, popups closed).
    let mut ed = super::lsp_tests::lsp_editor(true);
    ed.set_working_dir(Some("/w".into()));
    let doc = ed.open(Text::from("fn x() {}\n"), Some("src/a.rs".into()));
    ed.open_view(doc).unwrap();
    let (paths, _) = attaches(&mut ed);
    assert_eq!(paths, [PathBuf::from("/w/src/a.rs")]);
    ed.lsp_attached(doc, 7);
    ed.command_line("cd /other");
    ed.dir_changed(Ok("/other".into()));
    attaches(&mut ed);
    // Any `:set` re-checks every document's server.
    ed.command_line("set tab-width 8");
    assert_eq!(attaches(&mut ed), (vec![], false), "no reattach");
    assert!(ed.document(doc).unwrap().lsp_attachment().is_some());
}

#[test]
fn a_reload_asked_before_a_cd_still_lands_after_it() {
    // Stage 14's reload meets 13e's `:cd` (merge, 2026-12-03): the
    // worker reads `a.txt` before it changes directory (jobs run in
    // order), but `:cd` has already anchored the document's path to
    // `/w/a.txt`; the reply's relative path must still count as its file.
    let mut ed = editor();
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    ed.command_line("reload");
    let asked = ed.take_requests().into_iter().find_map(|r| match r {
        Request::Reload { path, force, .. } => Some((path, force)),
        _ => None,
    });
    assert_eq!(asked, Some((PathBuf::from("a.txt"), false)));
    ed.command_line("cd /other");
    let loaded = crate::file::Loaded {
        text: Text::from("xyz"),
        bom: false,
        lone_crs: 0,
        crs: 0,
        line_ending: crate::document::LineEnding::Lf,
        disk: crate::file::DiskState {
            size: 3,
            modified: None,
            hash: 1,
        },
    };
    ed.reloaded(doc, "a.txt".into(), false, Ok(loaded));
    ed.dir_changed(Ok("/other".into()));
    let d = ed.document(doc).unwrap();
    assert_eq!(d.text().to_string(), "xyz", "{}", ed.message());
    assert_eq!(d.path(), Some(Path::new("/w/a.txt")));
}
