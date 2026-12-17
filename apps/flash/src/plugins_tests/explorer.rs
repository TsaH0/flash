//! The explorer, driven without a terminal.

use super::*;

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
