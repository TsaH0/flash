//! The trouble plugin.

use super::*;

/// Two Rust files side by side in a temporary start directory, attached
/// to a pretend language server; the bundled plugins started.
pub(super) fn trouble_session() -> (
    tempfile::TempDir,
    Editor,
    Plugins,
    [flash_core::DocumentId; 2],
    [flash_core::ViewId; 2],
) {
    let dir = tempfile::tempdir().unwrap();
    let t = fs::canonicalize(dir.path()).unwrap();
    let mut ed = Editor::new(120, 40);
    for info in flash_syntax::languages() {
        ed.register_language(info, Owner::BUILTIN).unwrap();
    }
    crate::bundled::register(&mut ed);
    ed.load_config("config.toml", Some("[options]\nlsp = true\n"));
    let a = ed.open(Text::from("bad();\n    meh;\n"), Some(t.join("a.rs")));
    let va = ed.open_view(a).unwrap();
    ed.run_named("vsplit", &Context::default());
    let b = ed.open(Text::from("x note\n"), Some(t.join("b.rs")));
    let vb = ed.open_view(b).unwrap();
    ed.set_focus(va).unwrap();
    ed.take_requests();
    ed.lsp_attached(a, 7);
    ed.lsp_attached(b, 7);
    let mut plugins = Plugins::default();
    plugins.set_places(crate::files::Places {
        home: t.clone(),
        start: t.clone(),
        trash: t.join("trash"),
    });
    plugins.load_init(&mut ed, None);
    plugins.serve_startup(&mut ed);
    (dir, ed, plugins, [a, b], [va, vb])
}

#[test]
fn trouble_lists_project_diagnostics_by_severity_and_jumps() {
    let (_d, mut ed, mut plugins, [a, b], [va, _]) = trouble_session();
    diagnose(
        &mut ed,
        a,
        &[(11, 14, "warning", "meh\nmore"), (0, 3, "error", "bad")],
    );
    diagnose(&mut ed, b, &[(2, 6, "info", "a note")]);
    keys(&mut ed, &mut plugins, "space q q");
    assert_eq!(ed.panels().count(), 1, "{}", ed.message());
    assert_eq!(
        pane(&ed, 1),
        "a.rs  (2)\n  E 1:1  bad\n  W 2:5  meh\nb.rs  (1)\n  I 1:3  a note",
        "{}",
        ed.message()
    );
    // The dock has the focus; `ret` on the warning goes there.
    keys(&mut ed, &mut plugins, "j j ret");
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(ed.selection(va).unwrap().primary().start(), 11);
    // The same key closes it.
    keys(&mut ed, &mut plugins, "space q q");
    assert_eq!(ed.panels().count(), 0);
}

#[test]
fn trouble_follows_new_diagnostics_and_edits() {
    let (_d, mut ed, mut plugins, [a, _], _) = trouble_session();
    diagnose(&mut ed, a, &[(0, 3, "error", "bad")]);
    keys(&mut ed, &mut plugins, "space q b");
    assert_eq!(pane(&ed, 1), "a.rs  (1)\n  E 1:1  bad");
    // Open and idle: once the opening's own refresh has run, nothing is
    // timed (no polling; an unchanged list arms nothing).
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(ed.deadline(), None);
    // New diagnostics are an event: the list follows 200 ms after.
    diagnose(&mut ed, a, &[(0, 3, "error", "bad"), (11, 14, "hint", "h")]);
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "a.rs  (2)\n  E 1:1  bad\n  H 2:5  h");
    // A line added above: the list follows, 200 ms after the edit.
    let dock = ed.focus().unwrap();
    let va = ed.tiles()[0].0;
    ed.set_focus(va).unwrap();
    keys(&mut ed, &mut plugins, "O esc");
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "a.rs  (2)\n  E 2:1  bad\n  H 3:5  h");
    // The last diagnostics cleared: the list says so.
    diagnose(&mut ed, a, &[]);
    let later = ed.now().saturating_add(Duration::from_millis(250));
    ed.tick_at(later);
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "  nothing");
    // `q` closes it, from the dock.
    ed.set_focus(dock).unwrap();
    keys(&mut ed, &mut plugins, "q");
    assert_eq!(ed.panels().count(), 0);
}

#[test]
fn trouble_lists_the_buffers_todos() {
    let (_d, mut ed, mut plugins, _, [va, _]) = trouble_session();
    ed.set_focus(va).unwrap();
    keys(
        &mut ed,
        &mut plugins,
        "i / / space T O D O : space f i x space i t ret esc",
    );
    keys(&mut ed, &mut plugins, "space q t");
    assert_eq!(pane(&ed, 1), "  TODO 1:  fix it", "{}", ed.message());
    keys(&mut ed, &mut plugins, "ret");
    assert_eq!(ed.focus(), Some(va));
    assert_eq!(ed.selection(va).unwrap().primary().start(), 3);
}

#[test]
fn trouble_symbols_come_from_the_language_server() {
    use flash_core::lsp::{Location, Reply, ReplyBody, Symbol};
    let (_d, mut ed, mut plugins, [a, _], [va, _]) = trouble_session();
    ed.run_named("trouble-symbols", &Context::default());
    // The pump, with the plugin's symbols request answered.
    let mut answered = false;
    for _ in 0..20 {
        plugins.resume_due(&mut ed);
        for r in ed.take_requests() {
            if let flash_core::Request::Plugin { by, op } = r {
                plugins.serve(&mut ed, by, op);
            } else if let flash_core::Request::LspCall(c) = r {
                let revision = ed.document(a).unwrap().revision();
                let sym = |name: &str, container: Option<&str>, off: usize, line: u32| Symbol {
                    name: name.into(),
                    kind: 12,
                    container: container.map(Into::into),
                    extent: None,
                    location: Location {
                        path: "a.rs".into(),
                        open: Some((a, revision, off)),
                        line,
                        character: 0,
                        utf16: false,
                        end: None,
                    },
                };
                ed.lsp_reply(Reply {
                    id: c.id,
                    session: 7,
                    doc: c.doc,
                    revision: c.revision,
                    body: ReplyBody::Symbols(vec![
                        sym("bad", None, 0, 0),
                        sym("meh", Some("bad"), 11, 1),
                    ]),
                });
                answered = true;
            }
        }
        if answered {
            break;
        }
    }
    assert!(answered);
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "  function bad  :1\n    function meh  :2");
    // The symbols list leaves the focus in the file.
    assert_eq!(ed.focus(), Some(va));
}

/// Regression: the symbols list answered after the dock was switched to the
/// TODOs is dropped, not shown under the TODOs' title.
#[test]
fn trouble_drops_a_late_answer_for_a_list_no_longer_shown() {
    use flash_core::lsp::{Location, Reply, ReplyBody, Symbol};
    let (_d, mut ed, mut plugins, [a, _], [va, _]) = trouble_session();
    ed.set_focus(va).unwrap();
    keys(
        &mut ed,
        &mut plugins,
        "i / / space T O D O : space x ret esc",
    );
    ed.run_named("trouble-symbols", &Context::default());
    // Its request, held back.
    let mut call = None;
    for _ in 0..20 {
        plugins.resume_due(&mut ed);
        for r in ed.take_requests() {
            match r {
                flash_core::Request::Plugin { by, op } => {
                    plugins.serve(&mut ed, by, op);
                }
                flash_core::Request::LspCall(c) => call = Some(c),
                _ => {}
            }
        }
        if call.is_some() {
            break;
        }
    }
    let call = call.expect("a symbols request");
    // The dock switched to the TODOs meanwhile.
    ed.run_named("trouble-todos", &Context::default());
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "  TODO 1:  x");
    // The late answer.
    let revision = ed.document(a).unwrap().revision();
    ed.lsp_reply(Reply {
        id: call.id,
        session: 7,
        doc: call.doc,
        revision: call.revision,
        body: ReplyBody::Symbols(vec![Symbol {
            name: "late".into(),
            kind: 12,
            container: None,
            extent: None,
            location: Location {
                path: "a.rs".into(),
                open: Some((a, revision, 0)),
                line: 0,
                character: 0,
                utf16: false,
                end: None,
            },
        }]),
    });
    pump(&mut ed, &mut plugins);
    assert_eq!(pane(&ed, 1), "  TODO 1:  x");
    assert_eq!(ed.panels().next().unwrap().title, "trouble: todos");
}
