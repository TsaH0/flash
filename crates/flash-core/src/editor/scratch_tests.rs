//! Stage 13a-1 T2: scratch buffers a plugin owns.

use super::test_keys::press;
use super::*;

fn editor() -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("main"), Some("/w/main.rs".into()));
    let view = ed.open_view(doc).unwrap();
    (ed, doc, view)
}

fn spec(name: &str, read_only: bool, listed: bool) -> ScratchSpec {
    ScratchSpec {
        name: name.into(),
        text: Text::from("one\ntwo\n"),
        language: None,
        read_only,
        listed,
    }
}

fn text(ed: &Editor, doc: DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

#[test]
fn a_read_only_scratch_refuses_the_user_but_not_its_owner() {
    let (mut ed, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let q = ed.new_owner("q").unwrap();
    let doc = ed.open_scratch(p, spec("p:list", true, false)).unwrap();
    assert_eq!(ed.document(doc).unwrap().name(), Some("p:list"));
    let v = ed.open_view(doc).unwrap();
    press(&mut ed, "i x esc");
    assert_eq!(text(&ed, doc), "one\ntwo\n", "the user cannot type in it");
    ed.replace_scratch_text(p, doc, "three\n").unwrap();
    assert_eq!(text(&ed, doc), "three\n");
    assert!(
        ed.replace_scratch_text(q, doc, "no\n").is_err(),
        "only its owner"
    );
    press(&mut ed, "u");
    assert_eq!(text(&ed, doc), "three\n", "not in the undo history");
    let _ = v;
}

#[test]
fn scratch_buffers_go_with_their_owner_and_hide_from_the_buffer_picker() {
    let (mut ed, _, main) = editor();
    let p = ed.new_owner("p").unwrap();
    let hidden = ed.open_scratch(p, spec("p:hidden", false, false)).unwrap();
    let listed = ed.open_scratch(p, spec("p:listed", false, true)).unwrap();
    let hv = ed.open_view(hidden).unwrap();
    ed.open_view(listed).unwrap();
    ed.set_focus(main).unwrap();
    ed.run_named("picker-buffers", &Context::default());
    // main.rs and p:listed; not p:hidden, though a view shows it.
    assert_eq!(ed.picker().unwrap().total(), 2);
    ed.run_named("picker-close", &Context::default());
    ed.remove_owner(p);
    assert!(ed.document(hidden).is_none() && ed.document(listed).is_none());
    assert!(ed.view(hv).is_none());
}
