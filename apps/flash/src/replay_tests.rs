//! What a replayed event asks for.

use std::fs;

use flash_core::{Context, Editor, Text};

use super::*;
use crate::plugins::Plugins;

#[test]
fn a_plugin_request_that_queues_another_is_served_in_the_same_event() {
    let dir = tempfile::tempdir().unwrap();
    let init = dir.path().join("init.luau");
    fs::write(&init, r#"local ed = ... ed:load_plugin("b.luau")"#).unwrap();
    fs::write(
        dir.path().join("b.luau"),
        r#"local ed = ... ed:command("b-hi", "", function(ed) ed:notify("hi") end)"#,
    )
    .unwrap();
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    let mut plugins = Plugins::default();
    plugins.load_init(&mut ed, Some(&init));
    serve(
        &mut ed,
        &WasmPlugins::new(Default::default(), None),
        &mut plugins,
    );
    ed.run_named("b-hi", &Context::default());
    assert_eq!(ed.message(), "hi", "init's load was served");
    // Reloading init asks to load b again: a request queued while one
    // was served.
    ed.run_named(
        "plugin-reload",
        &Context {
            arg: Some("init"),
            ..Context::default()
        },
    );
    serve(
        &mut ed,
        &WasmPlugins::new(Default::default(), None),
        &mut plugins,
    );
    assert_eq!(
        ed.take_requests(),
        vec![],
        "nothing left for the next event"
    );
    assert_eq!(ed.message(), "b is already loaded; plugin-reload b");
}
