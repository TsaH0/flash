//! Repeated use of the plugins does not grow.

use super::*;

/// What a leak would grow: the VM's memory after a collection, the
/// editor's views, documents and registry slots, and a document's marks.
fn footprint(ed: &Editor, plugins: &Plugins, doc: flash_core::DocumentId) -> (usize, String) {
    let marks = ed.document(doc).map_or(0, |d| d.markers().iter().count());
    (
        plugins.collected_memory(),
        format!(
            "views {} documents {} marks {} slots {:?}",
            ed.views().count(),
            ed.documents().count(),
            marks,
            ed.registry_slots()
        ),
    )
}

/// Runs `cycle` 20 times to warm up, then 200 more: the VM may not grow
/// past slack, and the editor's counts not at all.
fn soak(
    ed: &mut Editor,
    plugins: &mut Plugins,
    doc: flash_core::DocumentId,
    mut cycle: impl FnMut(&mut Editor, &mut Plugins),
) {
    for _ in 0..20 {
        cycle(ed, plugins);
    }
    let (m0, counts0) = footprint(ed, plugins, doc);
    for _ in 0..200 {
        cycle(ed, plugins);
    }
    let (m1, counts1) = footprint(ed, plugins, doc);
    assert_eq!(counts1, counts0, "{}", ed.message());
    assert!(
        m1 <= m0 + 64 * 1024,
        "the VM grew from {m0} to {m1} bytes over 200 cycles"
    );
}

#[test]
fn notes_soak_editing_styling_preview_and_splits() {
    let (_d, _t, mut ed, mut plugins) = notes_session();
    keys(&mut ed, &mut plugins, "space n f esc");
    let v = ed.focus().unwrap();
    let doc = ed.view(v).unwrap().doc();
    soak(&mut ed, &mut plugins, doc, |ed, plugins| {
        ed.set_focus(v).unwrap();
        ed.set_selection(v, flash_core::Selection::point(0))
            .unwrap();
        keys(ed, plugins, "space n p");
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "O [ [ I d e a ] ] esc");
        let later = ed.now().saturating_add(Duration::from_millis(200));
        ed.tick_at(later);
        pump(ed, plugins);
        keys(ed, plugins, "x d");
        ed.run_named("split", &Context::default());
        pump(ed, plugins);
        let later = ed.now().saturating_add(Duration::from_millis(50));
        ed.tick_at(later);
        pump(ed, plugins);
        ed.run_named("close-view", &Context::default());
        pump(ed, plugins);
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "space n p");
    });
    assert_eq!(
        ed.document(doc).unwrap().text().to_string().lines().next(),
        Some("# Home")
    );
}

#[test]
fn agent_and_agent_files_soak_opening_and_closing() {
    let (_d, t, fake, mut ed, mut plugins, rx) = agent_session();
    let config = format!(
        "[plugins]\nenabled = [\"agent\"]\n[plugins.agent]\nallow = [\"run:{}\", \"fs.read:{t}\"]\n\
         [plugins.agent-files]\nallow = [\"fs.read:{t}\", \"fs.write:{t}\", \"open:{t}\"]\n",
        fake.display(),
        t = t.display()
    );
    ed.load_config("config.toml", Some(&config));
    let v = ed.focus().unwrap();
    let doc = ed.view(v).unwrap().doc();
    ed.run_named("agent", &Context::default());
    pump(&mut ed, &mut plugins);
    ed.set_option_text(
        flash_core::Scope::Global,
        "agent-program",
        &fake.display().to_string(),
    )
    .unwrap();
    ed.run_named(
        "agent-ask",
        &Context {
            arg: Some("fix it"),
            ..Context::default()
        },
    );
    until(&mut ed, &mut plugins, &rx, |ed| {
        ed.document(doc).unwrap().text() == "two\n"
    });
    ed.set_focus(v).unwrap();
    keys(&mut ed, &mut plugins, "q");
    soak(&mut ed, &mut plugins, doc, |ed, plugins| {
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "space a");
        keys(ed, plugins, "q");
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "space A");
        keys(ed, plugins, "j k q");
        let later = ed.now().saturating_add(Duration::from_millis(1100));
        ed.tick_at(later);
        pump(ed, plugins);
    });
}

#[test]
fn mail_soak_opening_threads_and_closing() {
    let (_d, _t, mut ed, mut plugins) = mail_session();
    let v = ed.focus().unwrap();
    let doc = ed.view(v).unwrap().doc();
    soak(&mut ed, &mut plugins, doc, |ed, plugins| {
        ed.set_focus(v).unwrap();
        keys(ed, plugins, "space i");
        keys(ed, plugins, "ret");
        keys(ed, plugins, "q q");
    });
}
