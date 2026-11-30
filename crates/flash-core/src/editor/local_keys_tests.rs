//! Stage 13a-1 T2: key layers local to a buffer or a pane.

use super::test_keys::press;
use super::*;

/// A body that says `word`.
fn says(word: &'static str) -> impl Fn(&mut Editor, &Context<'_>) -> Effects + 'static {
    move |ed: &mut Editor, _: &Context<'_>| ed.notify(word)
}

fn editor() -> (Editor, DocumentId, ViewId, ViewId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc"), None);
    let v1 = ed.open_view(doc).unwrap();
    let v2 = ed.open_view(doc).unwrap();
    let other = ed.open(Text::from("xyz"), None);
    let v3 = ed.open_view(other).unwrap();
    for name in ["a", "b", "c", "x", "y"] {
        ed.register_command(name, Owner::CONFIG, "", says(name))
            .unwrap();
    }
    (ed, doc, v1, v2, v3)
}

fn pressed(ed: &mut Editor, view: ViewId, keys: &str) -> String {
    ed.set_focus(view).unwrap();
    ed.notify("");
    press(ed, keys);
    ed.message().to_owned()
}

#[test]
fn local_layers_resolve_view_then_buffer_then_global() {
    let (mut ed, doc, v1, v2, v3) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.bind_keys(p, ModeId::NORMAL, &[("Q", "a")]).unwrap();
    ed.bind_local(p, LocalTarget::Doc(doc), ModeId::NORMAL, &[("Q", "b")])
        .unwrap();
    ed.bind_local(p, LocalTarget::View(v1), ModeId::NORMAL, &[("Q", "c")])
        .unwrap();
    assert_eq!(pressed(&mut ed, v1, "Q"), "c");
    assert_eq!(pressed(&mut ed, v2, "Q"), "b");
    assert_eq!(pressed(&mut ed, v3, "Q"), "a");
    // Removing a layer: an empty list.
    ed.bind_local(p, LocalTarget::View(v1), ModeId::NORMAL, &[])
        .unwrap();
    assert_eq!(pressed(&mut ed, v1, "Q"), "b");
}

#[test]
fn two_owners_attach_local_keys_to_one_buffer() {
    let (mut ed, doc, v1, _, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let q = ed.new_owner("q").unwrap();
    ed.bind_local(p, LocalTarget::Doc(doc), ModeId::NORMAL, &[("F9", "x")])
        .unwrap();
    ed.bind_local(q, LocalTarget::Doc(doc), ModeId::NORMAL, &[("Y", "y")])
        .unwrap();
    assert_eq!(pressed(&mut ed, v1, "F9"), "x");
    assert_eq!(pressed(&mut ed, v1, "Y"), "y");
    ed.remove_owner(p);
    assert_eq!(pressed(&mut ed, v1, "Y"), "y");
    assert_eq!(pressed(&mut ed, v1, "F9"), "F9 is not bound");
}

#[test]
fn local_layers_go_with_their_target() {
    let (mut ed, doc, v1, v2, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.bind_local(p, LocalTarget::View(v1), ModeId::NORMAL, &[("Q", "c")])
        .unwrap();
    ed.bind_local(p, LocalTarget::Doc(doc), ModeId::NORMAL, &[("Q", "b")])
        .unwrap();
    assert_eq!(ed.keymap().local_layer_count(), 2);
    ed.close_view(v1).unwrap();
    assert_eq!(ed.keymap().local_layer_count(), 1);
    let _ = v2;
    ed.close_document(doc).unwrap();
    assert_eq!(ed.keymap().local_layer_count(), 0);
}

#[test]
fn a_pending_sequence_does_not_cross_panes() {
    let (mut ed, _, v1, v2, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.bind_local(p, LocalTarget::View(v1), ModeId::NORMAL, &[("Z Z", "c")])
        .unwrap();
    ed.set_focus(v1).unwrap();
    press(&mut ed, "Z");
    ed.set_focus(v2).unwrap();
    ed.notify("");
    press(&mut ed, "Z");
    assert_ne!(ed.message(), "c", "the sequence started in another pane");
}

/// Stage 13a-2: a local key that is a prefix in a lower layer (`space`,
/// the leader) runs at once in its target; the lower layer's longer
/// sequences under it are hidden there, and stay everywhere else.
#[test]
fn a_local_key_shadows_the_sequences_it_starts() {
    let (mut ed, doc, v1, _, v3) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.bind_keys(p, ModeId::NORMAL, &[("Q a", "a"), ("Q b", "b")])
        .unwrap();
    ed.bind_local(
        p,
        LocalTarget::Doc(doc),
        ModeId::NORMAL,
        &[("Q", "c"), ("W x", "x")],
    )
    .unwrap();
    assert_eq!(pressed(&mut ed, v1, "Q"), "c", "at once, no prefix pending");
    assert_eq!(pressed(&mut ed, v1, "W x"), "x");
    assert_eq!(
        pressed(&mut ed, v3, "Q a"),
        "a",
        "elsewhere the global ones"
    );
    // The built-in space leader too.
    ed.bind_local(p, LocalTarget::Doc(doc), ModeId::NORMAL, &[("space", "y")])
        .unwrap();
    assert_eq!(pressed(&mut ed, v1, "space"), "y");
}
