//! The multibuffer plugin.

use super::*;

const SOURCE: &str = "one\ntwo\nthree needle\nfour\nfive\nsix\nseven\neight\nnine needle\nten\n";

/// `a.txt` with `text` open in a temporary start directory, the bundled
/// plugins started with `config`.
fn session(
    text: &str,
    config: &str,
) -> (tempfile::TempDir, Editor, Plugins, flash_core::DocumentId) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let mut ed = Editor::new(120, 40);
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", Some(config));
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from(text), Some(t.join("a.txt")));
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (dir, ed, plugins, doc)
}

fn run(ed: &mut Editor, plugins: &mut Plugins, name: &str, arg: Option<&str>) {
    ed.run_named(
        name,
        &Context {
            arg,
            ..Context::default()
        },
    );
    pump(ed, plugins);
}

/// The focused view's text: the multibuffer, once a search has run.
fn shown(ed: &Editor) -> String {
    let view = ed.focus().unwrap();
    ed.view_document(view).unwrap().1.text().to_string()
}

fn source(ed: &Editor, doc: flash_core::DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

/// Puts the cursor at the start of `needle`'s first place in the focused
/// view.
fn at(ed: &mut Editor, needle: &str) {
    let offset = shown(ed).find(needle).unwrap();
    let view = ed.focus().unwrap();
    ed.set_selection(view, flash_core::Selection::point(offset))
        .unwrap();
}

#[test]
fn a_search_shows_each_match_with_its_context() {
    let (_d, mut ed, mut plugins, _) = session(SOURCE, "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    let text = shown(&ed);
    assert!(
        text.contains("a.txt:1 ───\none\ntwo\nthree needle\nfour\nfive\n\n"),
        "{text}"
    );
    assert!(
        text.ends_with("a.txt:7 ───\nseven\neight\nnine needle\nten\n"),
        "{text}"
    );
}

#[test]
fn matches_close_together_share_an_excerpt() {
    let (_d, mut ed, mut plugins, _) = session("a needle\nb\nc needle\nd\n", "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    let text = shown(&ed);
    assert_eq!(text.matches("c needle").count(), 1, "{text}");
}

#[test]
fn a_sync_writes_edits_back_and_nothing_else() {
    let (_d, mut ed, mut plugins, doc) = session(SOURCE, "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    at(&mut ed, "three");
    keys(&mut ed, &mut plugins, "i 3 esc");
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    assert_eq!(
        source(&ed, doc),
        SOURCE.replace("three", "3three"),
        "{}",
        ed.message()
    );
}

#[test]
fn syncs_follow_lines_earlier_syncs_added() {
    let (_d, mut ed, mut plugins, doc) = session(SOURCE, "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    at(&mut ed, "three");
    keys(&mut ed, &mut plugins, "i n e w ret esc");
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    at(&mut ed, "nine");
    keys(&mut ed, &mut plugins, "i 9 esc");
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    assert_eq!(
        source(&ed, doc),
        SOURCE
            .replace("three", "new\nthree")
            .replace("nine", "9nine"),
        "{}",
        ed.message()
    );
}

#[test]
fn a_sync_leaves_a_source_changed_since_alone() {
    let (_d, mut ed, mut plugins, doc) = session(SOURCE, "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    at(&mut ed, "three");
    keys(&mut ed, &mut plugins, "i 3 esc");
    let multibuffer = ed.focus().unwrap();
    // A line added above the excerpt, in the file itself.
    ed.run_named("vsplit", &Context::default());
    let view = ed.open_view(doc).unwrap();
    ed.set_focus(view).unwrap();
    at(&mut ed, "one");
    keys(&mut ed, &mut plugins, "i z e r o ret esc");
    let changed = source(&ed, doc);
    assert!(changed.starts_with("zero\none"), "{changed}");
    ed.set_focus(multibuffer).unwrap();
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    assert_eq!(source(&ed, doc), changed);
    assert!(ed.message().contains("1 changed since"), "{}", ed.message());
}

#[test]
fn a_sync_refuses_a_multibuffer_whose_headers_were_edited() {
    let (_d, mut ed, mut plugins, doc) = session(SOURCE, "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    at(&mut ed, "a.txt:7");
    keys(&mut ed, &mut plugins, "i x esc");
    at(&mut ed, "three");
    keys(&mut ed, &mut plugins, "i 3 esc");
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    assert_eq!(source(&ed, doc), SOURCE);
    assert!(ed.message().contains("headers"), "{}", ed.message());
}

#[test]
fn ret_goes_to_the_line_though_the_multibuffer_was_edited() {
    let (_d, mut ed, mut plugins, doc) = session(SOURCE, "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    // A line added in the first excerpt moves the second one down.
    at(&mut ed, "three");
    keys(&mut ed, &mut plugins, "i n e w ret esc");
    at(&mut ed, "eight");
    keys(&mut ed, &mut plugins, "ret");
    let view = ed.focus().unwrap();
    assert_eq!(shown(&ed), source(&ed, doc));
    assert_eq!(
        ed.selection(view).unwrap().primary().start(),
        SOURCE.find("eight").unwrap()
    );
}

#[test]
fn an_emptied_excerpt_takes_its_lines_out_and_can_be_filled_again() {
    let (_d, mut ed, mut plugins, doc) = session("a\nneedle\nb\n1\n2\n3\n4\nneedle\n5\n", "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    at(&mut ed, "a\nneedle");
    keys(&mut ed, &mut plugins, "x x x x d");
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    assert_eq!(source(&ed, doc), "2\n3\n4\nneedle\n5\n", "{}", shown(&ed));
    at(&mut ed, "5");
    keys(&mut ed, &mut plugins, "i x esc");
    at(&mut ed, "\n─── 2");
    keys(&mut ed, &mut plugins, "i n e w ret esc");
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    assert_eq!(
        source(&ed, doc),
        "new\n2\n3\n4\nneedle\nx5\n",
        "{}",
        ed.message()
    );
}

#[test]
fn next_and_previous_go_round_the_excerpts() {
    let (_d, mut ed, mut plugins, _) = session(SOURCE, "");
    run(&mut ed, &mut plugins, "multibuffer-search", Some("needle"));
    let line = |ed: &Editor| {
        let view = ed.focus().unwrap();
        let head = ed.selection(view).unwrap().primary().start();
        shown(ed)[head..].lines().next().unwrap().to_owned()
    };
    assert!(line(&ed).contains("a.txt:1"), "{}", line(&ed));
    for (press, at) in [
        ("] m", "a.txt:7"),
        ("] m", "a.txt:1"),
        ("[ m", "a.txt:7"),
        ("[ m", "a.txt:1"),
    ] {
        keys(&mut ed, &mut plugins, press);
        assert!(line(&ed).contains(at), "{press}: {}", line(&ed));
    }
}

#[test]
fn diagnostics_are_shown_with_their_context() {
    let (_d, mut ed, mut plugins, [a, b], _) = trouble::trouble_session();
    diagnose(&mut ed, a, &[(11, 14, "warning", "meh")]);
    diagnose(&mut ed, b, &[(2, 6, "error", "a note")]);
    keys(&mut ed, &mut plugins, "space M");
    let text = shown(&ed);
    assert!(
        text.ends_with("a.rs:1 ───\nbad();\n    meh;\n\n─── 2  b.rs:1 ───\nx note\n"),
        "{text}{}",
        ed.message()
    );
}

/// The end-of-line texts in the focused view: the line each is on, and it.
fn messages(ed: &Editor) -> Vec<(String, String)> {
    let doc = ed.view_document(ed.focus().unwrap()).unwrap().1;
    let text = doc.text().to_string();
    let mut list: Vec<(usize, String)> = doc
        .markers()
        .iter()
        .filter_map(|m| {
            let (said, _) = doc.markers().decor(m.id)?.text.as_ref()?;
            Some((m.start, said.to_string()))
        })
        .collect();
    list.sort();
    list.into_iter()
        .map(|(start, said)| {
            let line = text[start..].lines().next().unwrap_or("");
            (line.trim().to_owned(), said)
        })
        .collect()
}

/// Regression: only a dot said a line had a diagnostic, not what it was.
#[test]
fn diagnostics_say_what_is_wrong() {
    let (_d, mut ed, mut plugins, [a, b], _) = trouble::trouble_session();
    let long = "é".repeat(200);
    diagnose(
        &mut ed,
        a,
        &[
            (0, 3, "hint", "rename it"),
            (0, 3, "error", "bad call\nmore about it"),
            (11, 14, "warning", &long),
        ],
    );
    diagnose(&mut ed, b, &[(2, 6, "info", "a note")]);
    keys(&mut ed, &mut plugins, "space M");
    let got = messages(&ed);
    // The worst of a line's, its first line, and how many more there are.
    assert_eq!(got[0], ("bad();".into(), "■ bad call (+1)".into()));
    assert_eq!(got[1].0, "meh;");
    assert!(got[1].1.starts_with("▲ éé") && got[1].1.ends_with('…'));
    assert_eq!(got[2], ("x note".into(), "● a note".into()));
    assert_eq!(got.len(), 3);
}

/// Regression: the list stayed as it was when it was opened.
#[test]
fn diagnostics_follow_the_server() {
    let (_d, mut ed, mut plugins, [a, b], _) = trouble::trouble_session();
    keys(&mut ed, &mut plugins, "space M");
    assert!(shown(&ed).contains("No diagnostics"), "{}", shown(&ed));
    diagnose(&mut ed, b, &[(2, 6, "error", "wrong")]);
    settle(&mut ed, &mut plugins);
    assert_eq!(messages(&ed), [("x note".into(), "■ wrong".into())]);
    // The cursor stays on its line when a file's are put before it.
    at(&mut ed, "note");
    diagnose(&mut ed, a, &[(0, 3, "error", "bad")]);
    settle(&mut ed, &mut plugins);
    let head = ed.selection(ed.focus().unwrap()).unwrap().primary().start();
    assert!(shown(&ed)[head..].starts_with("note"), "{head}");
    // Edits not synced are kept; the list follows again after a sync.
    keys(&mut ed, &mut plugins, "i m y esc");
    diagnose(&mut ed, a, &[]);
    settle(&mut ed, &mut plugins);
    assert!(shown(&ed).contains("x mynote"), "{}", shown(&ed));
    assert!(shown(&ed).contains("a.rs:1"), "{}", shown(&ed));
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    assert_eq!(source(&ed, b), "x mynote\n");
    diagnose(&mut ed, b, &[(2, 8, "error", "still wrong")]);
    settle(&mut ed, &mut plugins);
    assert_eq!(messages(&ed), [("x mynote".into(), "■ still wrong".into())]);
    assert!(!shown(&ed).contains("a.rs"), "{}", shown(&ed));
}

/// New diagnostics change neither a search's list nor the focus.
#[test]
fn diagnostics_leave_other_views_alone() {
    let (_d, mut ed, mut plugins, [a, b], [va, _]) = trouble::trouble_session();
    diagnose(&mut ed, b, &[(2, 6, "error", "wrong")]);
    keys(&mut ed, &mut plugins, "space M");
    ed.set_focus(va).unwrap();
    diagnose(&mut ed, a, &[(0, 3, "error", "bad")]);
    settle(&mut ed, &mut plugins);
    assert_eq!(ed.focus(), Some(va));
    run(&mut ed, &mut plugins, "multibuffer-search", Some("note"));
    let before = shown(&ed);
    diagnose(&mut ed, a, &[]);
    settle(&mut ed, &mut plugins);
    assert_eq!(shown(&ed), before);
}

/// Lets the list follow: it waits 200 ms after the last change.
fn settle(ed: &mut Editor, plugins: &mut Plugins) {
    pump(ed, plugins);
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(ed, plugins);
}

/// With the grants, files not open are searched too; their edits wait for
/// the file to be open.
#[test]
fn a_granted_search_finds_files_not_open() {
    if crate::procs::find_on_path("rg").is_none() {
        eprintln!("skipped: no rg on PATH");
        return;
    }
    let (dir, mut ed, mut plugins, doc) = session(
        SOURCE,
        "[plugins.multibuffer]\nallow = [\"run:rg\", \"fs.read:.\", \"open:.\"]\n",
    );
    fs::write(dir.path().join("b:1.txt"), "other needle\n").unwrap();
    ed.run_named(
        "multibuffer-search",
        &Context {
            arg: Some("needle"),
            ..Context::default()
        },
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(10);
    while !shown(&ed).contains("# Search") {
        assert!(std::time::Instant::now() < deadline, "{}", ed.message());
        pump(&mut ed, &mut plugins);
        std::thread::sleep(Duration::from_millis(5));
    }
    let text = shown(&ed);
    assert!(text.ends_with("b:1.txt:1 ───\nother needle\n"), "{text}");
    assert!(text.contains("three needle"), "{text}");
    at(&mut ed, "other");
    keys(&mut ed, &mut plugins, "i x esc");
    run(&mut ed, &mut plugins, "multibuffer-sync", None);
    assert_eq!(
        ed.message(),
        "multibuffer: 0 synced, 1 not open (ret on one opens it)"
    );
    assert_eq!(source(&ed, doc), SOURCE);
    let opened = keys(&mut ed, &mut plugins, "ret");
    assert_eq!(opened.len(), 1, "{}", ed.message());
    assert!(opened[0].ends_with("b:1.txt"), "{opened:?}");
}
