//! The status line plugin.

use super::*;

/// A repository with `a.rs` committed, the buffer holding `buffer`; the
/// languages known, a pretend language server attached; the status line
/// package loaded (it starts git).
fn statusline_session(repo: bool, buffer: &str) -> (tempfile::TempDir, Editor, Plugins) {
    let dir = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(dir.path()).unwrap();
    fs::write(root.join("a.rs"), "1\n2\n3\n").unwrap();
    if repo {
        git_in(&root, &["init", "-q", "-b", "main"]);
        git_in(&root, &["config", "user.name", "Test"]);
        git_in(&root, &["config", "user.email", "test@example.invalid"]);
        git_in(&root, &["config", "commit.gpgsign", "false"]);
        git_in(&root, &["add", "a.rs"]);
        git_in(&root, &["commit", "-q", "-m", "first"]);
    }
    let mut ed = Editor::new(120, 40);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", Some("[options]\nlsp = true\n"));
    let doc = ed.open(Text::from(buffer), Some(root.join("a.rs")));
    ed.open_view(doc).unwrap();
    ed.take_requests();
    ed.lsp_attached(doc, 7);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: root.clone(),
        start: root.clone(),
        trash: root.join(".trash"),
    });
    plugins.load_init(&mut ed, None);
    let pkg = PathBuf::from(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/statusline"
    ));
    plugins.serve(&mut ed, Owner::BUILTIN, PluginOp::Load { path: pkg });
    pump(&mut ed, &mut plugins);
    (dir, ed, plugins)
}

fn segments(ed: &Editor) -> Vec<String> {
    ed.segment_texts().map(str::to_owned).collect()
}

#[test]
fn statusline_segments_show_branch_diff_diagnostics_language() {
    let (_d, mut ed, mut plugins) = statusline_session(true, "1\nTWO\n3\nnew\n");
    assert_eq!(segments(&ed), ["main +1 ~1", "rust"], "{}", ed.message());
    // Idle: nothing is timed (no polling).
    assert_eq!(ed.deadline(), None);
    let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
    // New diagnostics are an event: shown at once, with no key or tick.
    diagnose(
        &mut ed,
        doc,
        &[
            (0, 1, "error", "e"),
            (2, 5, "warning", "w"),
            (6, 7, "error", "e2"),
        ],
    );
    pump(&mut ed, &mut plugins);
    assert_eq!(segments(&ed), ["main +1 ~1", "E2 W1", "rust"]);
    // The last ones cleared: gone at once.
    diagnose(&mut ed, doc, &[]);
    pump(&mut ed, &mut plugins);
    assert_eq!(segments(&ed), ["main +1 ~1", "rust"]);
    assert_eq!(ed.deadline(), None);
}

#[test]
fn statusline_without_git_shows_the_rest() {
    let (_d, ed, _plugins) = statusline_session(false, "1\n");
    assert_eq!(segments(&ed), ["rust"], "{}", ed.message());
}
