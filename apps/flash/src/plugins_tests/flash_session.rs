//! The flash-session plugin.

use super::*;

/// An editor with `first` open and the bundled plugins started, its home,
/// start and data directories in `root`.
fn start(root: &Path, first: &str) -> (Editor, Plugins) {
    let mut ed = Editor::new(160, 40);
    crate::bundled::register(&mut ed);
    // Time budgets no busy machine runs out of: these tests are about what
    // the plugin does, not how fast an unoptimized build does it.
    let budgets = "[options]\nplugin-command-ms = 5000\nplugin-hook-ms = 1000\n";
    ed.load_config("config.toml", Some(budgets));
    assert_eq!(ed.config_errors(), []);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.to_path_buf(),
        start: root.to_path_buf(),
        trash: root.join("data/Trash"),
    });
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    ed.open_file(root.join(first), flash_core::Place::Focused);
    settle(&mut ed, &mut plugins);
    (ed, plugins)
}

/// A temporary directory holding `a.txt` to `e.txt`, ten lines each.
fn files() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    for name in ["a", "b", "c", "d", "e"] {
        let text: String = (0..10).map(|i| format!("{name}{i}\n")).collect();
        fs::write(root.join(format!("{name}.txt")), text).unwrap();
    }
    (dir, root)
}

/// Serves plugin work, loading the files it opens as the I/O worker would,
/// and fires the timers due within the next 5 s.
fn settle(ed: &mut Editor, plugins: &mut Plugins) {
    let now = ed.now();
    for step in 1..=50 {
        loop {
            let mut idle = true;
            // Opens are answered before their files load, as in the app.
            let opened: Vec<_> = {
                let (opens, rest): (Vec<_>, Vec<_>) = ed
                    .take_requests()
                    .into_iter()
                    .partition(|r| matches!(r, flash_core::Request::Open { .. }));
                for r in rest {
                    idle = false;
                    serve(ed, plugins, r);
                }
                opens
            };
            plugins.resume_due(ed);
            for r in opened {
                idle = false;
                crate::requests::execute(
                    ed,
                    r,
                    &mut Vec::new(),
                    &crate::requests::Settings::default(),
                )
                .unwrap();
            }
            if idle && !plugins.has_work(ed) {
                break;
            }
        }
        ed.tick_at(now.saturating_add(Duration::from_millis(100 * step)));
    }
}

fn serve(ed: &mut Editor, plugins: &mut Plugins, r: flash_core::Request) {
    match r {
        flash_core::Request::PluginIo { by, ticket, op } => {
            plugins.serve_io(ed, by, ticket, op, None);
        }
        flash_core::Request::Plugin { by, op } => {
            plugins.serve(ed, by, op);
        }
        // The picker worker, played here.
        flash_core::Request::PickerMatch(job) => {
            if let Some(done) = crate::picker::run_match(&job) {
                ed.picker_matched(done);
            }
        }
        _ => {}
    }
}

fn run(ed: &mut Editor, plugins: &mut Plugins, name: &str, arg: Option<&str>) {
    ed.run_named(
        name,
        &Context {
            arg,
            ..Context::default()
        },
    );
    settle(ed, plugins);
}

fn open(ed: &mut Editor, plugins: &mut Plugins, root: &Path, name: &str) {
    ed.open_file(root.join(name), flash_core::Place::Focused);
    settle(ed, plugins);
}

fn vsplit(ed: &mut Editor, plugins: &mut Plugins, root: &Path, name: &str) {
    ed.open_file(root.join(name), flash_core::Place::Split { vertical: true });
    settle(ed, plugins);
}

fn name_of(ed: &Editor, view: flash_core::ViewId) -> String {
    let (_, doc) = ed.view_document(view).unwrap();
    doc.path().map_or_else(String::new, |p| {
        p.file_name().unwrap().to_string_lossy().into_owned()
    })
}

/// The files on screen, left to right.
fn on_screen(ed: &Editor) -> Vec<String> {
    ed.tiles().iter().map(|&(v, _)| name_of(ed, v)).collect()
}

fn focused(ed: &Editor) -> String {
    name_of(ed, ed.focus().unwrap())
}

/// The saved session's files, by name, in order.
fn saved(root: &Path, session: &str) -> Vec<String> {
    let path = root.join(format!(
        "data/flash/plugins/flash-session/sessions/{session}.json"
    ));
    let text = fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let files = text.split("\"files\":[").nth(1).unwrap();
    files[..files.find(']').unwrap()]
        .split(',')
        .filter(|p| !p.is_empty())
        .map(|p| p.trim_matches('"').rsplit('/').next().unwrap().to_owned())
        .collect()
}

fn cursor(ed: &Editor) -> usize {
    ed.selection(ed.focus().unwrap()).unwrap().primary().head()
}

fn put_cursor(ed: &mut Editor, at: usize) {
    ed.set_selection(ed.focus().unwrap(), flash_core::Selection::point(at))
        .unwrap();
}

#[test]
fn a_session_reopens_with_its_splits_focus_and_cursors() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    vsplit(&mut ed, &mut plugins, &root, "b.txt");
    vsplit(&mut ed, &mut plugins, &root, "c.txt");
    put_cursor(&mut ed, 9);
    ed.run_named("jump-view-left", &Context::default());
    put_cursor(&mut ed, 6);
    run(&mut ed, &mut plugins, "session-save", None);
    assert_eq!(focused(&ed), "b.txt");

    let (mut ed, mut plugins) = start(&root, "e.txt");
    run(&mut ed, &mut plugins, "session-reopen", None);
    assert_eq!(on_screen(&ed), ["a.txt", "b.txt", "c.txt"]);
    assert_eq!(focused(&ed), "b.txt");
    assert_eq!(cursor(&ed), 6);
    ed.run_named("jump-view-right", &Context::default());
    assert_eq!(cursor(&ed), 9);
}

#[test]
fn files_not_on_screen_reopen_as_buffers_not_splits() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    put_cursor(&mut ed, 12);
    open(&mut ed, &mut plugins, &root, "b.txt");
    open(&mut ed, &mut plugins, &root, "c.txt");
    run(&mut ed, &mut plugins, "session-save", None);

    let (mut ed, mut plugins) = start(&root, "e.txt");
    run(&mut ed, &mut plugins, "session-open", Some("work"));
    assert_eq!(on_screen(&ed), ["c.txt"]);
    assert_eq!(saved(&root, "work"), ["a.txt", "b.txt", "c.txt"]);
    open(&mut ed, &mut plugins, &root, "a.txt");
    assert_eq!(cursor(&ed), 12);
}

/// The file on screen is already the one to show, but a hidden one has to
/// be opened first, in its tile.
#[test]
fn a_hidden_file_opened_on_the_way_does_not_stay_on_screen() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    open(&mut ed, &mut plugins, &root, "b.txt");
    run(&mut ed, &mut plugins, "session-stop", None);

    let (mut ed, mut plugins) = start(&root, "b.txt");
    run(&mut ed, &mut plugins, "session-reopen", None);
    assert_eq!(on_screen(&ed), ["b.txt"]);
    assert_eq!(saved(&root, "work"), ["a.txt", "b.txt"]);
}

#[test]
fn switching_sessions_keeps_their_files_apart() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("one"));
    open(&mut ed, &mut plugins, &root, "b.txt");
    run(&mut ed, &mut plugins, "session-stop", None);

    let (mut ed, mut plugins) = start(&root, "c.txt");
    run(&mut ed, &mut plugins, "session-start", Some("two"));
    run(&mut ed, &mut plugins, "session-open", Some("one"));
    open(&mut ed, &mut plugins, &root, "d.txt");
    run(&mut ed, &mut plugins, "session-open", Some("two"));
    open(&mut ed, &mut plugins, &root, "e.txt");
    assert_eq!(saved(&root, "one"), ["a.txt", "b.txt", "d.txt"]);
    assert_eq!(saved(&root, "two"), ["c.txt", "e.txt"]);
}

#[test]
fn a_file_removed_from_a_session_stays_out_while_it_is_shown() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    vsplit(&mut ed, &mut plugins, &root, "b.txt");
    run(&mut ed, &mut plugins, "session-remove", None);
    // The picker's first item.
    ed.handle(&flash_core::Event::Key(
        flash_core::parse_sequence("ret").unwrap()[0],
    ));
    settle(&mut ed, &mut plugins);
    assert_eq!(saved(&root, "work"), ["b.txt"], "{}", ed.message());
    ed.run_named("next-tile", &Context::default());
    settle(&mut ed, &mut plugins);
    run(&mut ed, &mut plugins, "session-save", None);
    assert_eq!(saved(&root, "work"), ["b.txt"]);
    // Asked for by name, it is back.
    run(&mut ed, &mut plugins, "session-add", None);
    assert_eq!(saved(&root, "work").len(), 2);
}

#[test]
fn a_session_saves_itself_as_files_are_shown() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    open(&mut ed, &mut plugins, &root, "b.txt");
    assert_eq!(saved(&root, "work"), ["a.txt", "b.txt"]);
    ed.set_option_text(flash_core::Scope::Global, "session-autosave", "false")
        .unwrap();
    open(&mut ed, &mut plugins, &root, "c.txt");
    assert_eq!(saved(&root, "work"), ["a.txt", "b.txt"]);
}

#[test]
fn a_file_outside_the_grant_is_reported_and_the_rest_reopens() {
    let (_d, root) = files();
    let outside = tempfile::tempdir().unwrap();
    let far = fs::canonicalize(outside.path()).unwrap().join("far.txt");
    fs::write(&far, "far\n").unwrap();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    ed.open_file(far, flash_core::Place::Focused);
    settle(&mut ed, &mut plugins);
    open(&mut ed, &mut plugins, &root, "b.txt");

    let (mut ed, mut plugins) = start(&root, "e.txt");
    run(&mut ed, &mut plugins, "session-open", Some("work"));
    assert_eq!(on_screen(&ed), ["b.txt"]);
    assert!(
        ed.message().contains("1 of 3 files not opened") && ed.message().contains("far.txt"),
        "{}",
        ed.message()
    );
}

#[test]
fn a_deleted_session_is_gone_and_not_the_one_to_reopen() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("one"));
    run(&mut ed, &mut plugins, "session-start", Some("two"));
    run(&mut ed, &mut plugins, "session-delete", Some("two"));
    ed.handle(&flash_core::Event::Key(
        flash_core::parse_sequence("y").unwrap()[0],
    ));
    settle(&mut ed, &mut plugins);
    assert!(
        !root
            .join("data/flash/plugins/flash-session/sessions/two.json")
            .exists()
    );
    run(&mut ed, &mut plugins, "session-reopen", None);
    assert!(ed.message().contains("one"), "{}", ed.message());
}

#[test]
fn a_damaged_session_file_is_reported_and_changes_nothing() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    let dir = root.join("data/flash/plugins/flash-session/sessions");
    fs::write(dir.join("bad.json"), "{").unwrap();
    run(&mut ed, &mut plugins, "session-open", Some("bad"));
    assert!(
        ed.message().contains("not a session file"),
        "{}",
        ed.message()
    );
    run(&mut ed, &mut plugins, "session-status", None);
    assert!(ed.message().contains("\"work\""), "{}", ed.message());
    // Fields of the wrong kind are dropped.
    fs::write(
        dir.join("odd.json"),
        r#"{"files":[1,null],"tiles":{"x":2},"cursors":{"/x":{"ranges":[-1]}},"focused":3}"#,
    )
    .unwrap();
    run(&mut ed, &mut plugins, "session-open", Some("odd"));
    assert!(ed.message().contains("0 files"), "{}", ed.message());
}

#[test]
fn a_session_name_cannot_leave_the_sessions_directory() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("../../up x"));
    let dir = root.join("data/flash/plugins/flash-session/sessions");
    let names: Vec<_> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().into_string().unwrap())
        .collect();
    assert_eq!(names.len(), 1, "{names:?}");
    assert!(
        !names[0].contains('/') && !names[0].starts_with('.'),
        "{names:?}"
    );
}

#[test]
fn an_existing_session_is_replaced_only_when_confirmed() {
    let (_d, root) = files();
    let (mut ed, mut plugins) = start(&root, "a.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    run(&mut ed, &mut plugins, "session-stop", None);
    open(&mut ed, &mut plugins, &root, "b.txt");
    run(&mut ed, &mut plugins, "session-start", Some("work"));
    ed.handle(&flash_core::Event::Key(
        flash_core::parse_sequence("n").unwrap()[0],
    ));
    settle(&mut ed, &mut plugins);
    assert_eq!(saved(&root, "work"), ["a.txt"]);
}
