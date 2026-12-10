//! ADR-022: session clients, each with its own focus, screen, prompt,
//! pickers and floats; following clients share the tiles, independent
//! ones have their own.

use super::test_keys::press;
use super::*;

fn editor(s: &str) -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, doc, view)
}

fn float_spec(doc: DocumentId) -> PanelSpec {
    PanelSpec {
        kind: PanelKind::Float { collapse_below: 0 },
        title: "F".into(),
        header: String::new(),
        footer: String::new(),
        panes: vec![PaneSpec {
            doc,
            width: None,
            primary: true,
        }],
    }
}

fn text(ed: &Editor, doc: DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

#[test]
fn a_single_client_editor_has_no_client_table() {
    let (mut ed, _, _) = editor("x");
    assert_eq!(ed.acting_client(), ClientId::HOME);
    assert_eq!(ed.client_ids(), vec![ClientId::HOME]);
    assert!(ed.clients.is_none());
    assert!(ed.switch_client(ClientId::HOME).is_ok());
    assert_eq!(
        ed.switch_client(ClientId(7)),
        Err(ClientError::NoSuchClient(ClientId(7)))
    );
    assert!(ed.clients.is_none());
}

#[test]
fn following_clients_share_the_tiles_and_keep_their_own_screen() {
    let (mut ed, _, v) = editor("one\ntwo\n");
    let a = ed.attach_client(ClientMode::Following, 120, 40);
    let b = ed.attach_client(ClientMode::Following, 60, 20);
    assert_ne!(a, b);
    ed.switch_client(a).unwrap();
    assert_eq!(ed.acting_client(), a);
    assert_eq!(ed.screen(), (120, 40));
    assert_eq!(ed.focus(), Some(v));
    press(&mut ed, "C-w v");
    let split = ed.focus().unwrap();
    assert_ne!(split, v);
    assert_eq!(ed.tiles().len(), 2);
    ed.switch_client(b).unwrap();
    assert_eq!(ed.screen(), (60, 20));
    // The split is the session's; b's focus stayed where it was.
    assert_eq!(ed.tiles().len(), 2);
    assert_eq!(ed.focus(), Some(v));
    let width: u16 = ed.tiles().iter().map(|(_, r)| r.width).sum();
    assert!(width <= 60);
    ed.switch_client(ClientId::HOME).unwrap();
    assert_eq!(ed.screen(), (80, 24));
    assert_eq!(ed.tiles().len(), 2);
}

#[test]
fn an_independent_client_splits_alone_over_the_same_documents() {
    let (mut ed, doc, v) = editor("abc\n");
    let i = ed.attach_client(ClientMode::Independent, 80, 24);
    ed.switch_client(i).unwrap();
    assert_eq!(ed.client_mode(), ClientMode::Independent);
    let own = ed.focus().unwrap();
    assert_ne!(own, v, "a view of its own");
    assert_eq!(ed.view(own).unwrap().doc(), doc);
    press(&mut ed, "C-w v");
    assert_eq!(ed.tiles().len(), 2);
    press(&mut ed, "i X esc");
    assert_eq!(text(&ed, doc), "Xabc\n");
    ed.switch_client(ClientId::HOME).unwrap();
    // The session's tiles are as they were; the text is the document's.
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.focus(), Some(v));
    assert_eq!(text(&ed, doc), "Xabc\n");
    assert!(!ed.tiles().iter().any(|(t, _)| *t == own));
}

#[test]
fn a_prompt_and_a_float_belong_to_the_client_that_opened_them() {
    let (mut ed, doc, _) = editor("x\n");
    let owner = ed.new_owner("test").unwrap();
    let a = ed.attach_client(ClientMode::Following, 80, 24);
    let b = ed.attach_client(ClientMode::Following, 80, 24);
    ed.switch_client(a).unwrap();
    let panel = ed.open_panel(owner, float_spec(doc), None).unwrap();
    press(&mut ed, ":");
    assert!(ed.prompt().is_some());
    assert_eq!(ed.panels().count(), 1);
    ed.switch_client(b).unwrap();
    assert!(ed.prompt().is_none(), "a's prompt is not b's");
    assert_eq!(ed.panels().count(), 0, "a's float is not drawn on b");
    assert!(ed.panel_panes().is_empty());
    ed.switch_client(a).unwrap();
    assert!(ed.prompt().is_some());
    assert_eq!(ed.panels().count(), 1);
    // A detached client's floats close.
    ed.detach_client(a).unwrap();
    assert!(ed.panel_views(panel).is_empty());
    assert_eq!(ed.acting_client(), ClientId::HOME);
}

#[test]
fn pending_keys_and_counts_are_each_clients_own() {
    let (mut ed, _, _) = editor("x\n");
    let a = ed.attach_client(ClientMode::Following, 80, 24);
    let b = ed.attach_client(ClientMode::Following, 80, 24);
    ed.switch_client(a).unwrap();
    press(&mut ed, "3 g");
    assert!(ed.count().is_some());
    assert!(ed.pending_keys().is_some());
    ed.switch_client(b).unwrap();
    assert!(ed.count().is_none());
    assert!(ed.pending_keys().is_none());
    ed.switch_client(a).unwrap();
    assert_eq!(ed.count().map(|c| c.get()), Some(3));
    assert!(ed.pending_keys().is_some());
}

#[test]
fn detaching_keeps_documents_edits_and_history() {
    let (mut ed, doc, _) = editor("abc\n");
    let i = ed.attach_client(ClientMode::Independent, 80, 24);
    ed.with_client(i, |ed| press(ed, "i 1 2 esc")).unwrap();
    assert_eq!(ed.acting_client(), ClientId::HOME);
    assert_eq!(text(&ed, doc), "12abc\n");
    let views_before = ed.views.len();
    ed.detach_client(i).unwrap();
    assert!(!ed.has_client(i));
    assert_eq!(ed.views.len(), views_before - 1, "its own view closed");
    assert_eq!(text(&ed, doc), "12abc\n");
    assert!(ed.document(doc).unwrap().is_modified());
    press(&mut ed, "u");
    assert_eq!(text(&ed, doc), "abc\n", "undo history survives");
    assert_eq!(ed.detach_client(ClientId::HOME), Err(ClientError::Home));
    assert_eq!(ed.detach_client(i), Err(ClientError::NoSuchClient(i)));
}

#[test]
fn a_view_closed_by_another_client_leaves_the_tiles() {
    let (mut ed, _, v) = editor("x\n");
    let other = ed.open(Text::from("y\n"), None);
    let a = ed.attach_client(ClientMode::Following, 80, 24);
    let i = ed.attach_client(ClientMode::Independent, 80, 24);
    ed.switch_client(a).unwrap();
    press(&mut ed, "C-w v");
    let w = ed.open_view(other).unwrap();
    assert!(ed.tiles().iter().any(|(t, _)| *t == w));
    ed.switch_client(i).unwrap();
    // The independent client closes the session's other document.
    ed.close_document(other).unwrap();
    ed.switch_client(a).unwrap();
    assert!(ed.tiles().iter().all(|(t, _)| ed.view(*t).is_some()));
    assert!(ed.focus().is_some_and(|f| ed.view(f).is_some()));
    ed.switch_client(ClientId::HOME).unwrap();
    assert!(ed.tiles().iter().any(|(t, _)| *t == v));
}
