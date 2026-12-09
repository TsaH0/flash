//! ADR-020: declarative surfaces on panels, keys on them, and their
//! events for their owners.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;
use crate::text::Text;
use crate::ui::{ListItem, UiNode};

fn editor() -> (Editor, ViewId) {
    let mut ed = Editor::new_minimal(80, 24);
    let doc = ed.open(Text::from("main\n"), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn list(n: usize) -> UiNode {
    UiNode::List {
        id: "files".into(),
        items: (0..n)
            .map(|i| ListItem {
                key: format!("k{i}").into(),
                spans: vec![StatusSpan::plain(format!("file {i}"))],
                action_id: (i == 1).then(|| "open".into()),
            })
            .collect(),
        selected: 0,
        scroll: 0,
    }
}

/// `owner`'s `core.ui` events, as JSON.
fn events_of(ed: &mut Editor, owner: Owner) -> Rc<RefCell<Vec<serde_json::Value>>> {
    let seen = Rc::new(RefCell::new(Vec::new()));
    let into = Rc::clone(&seen);
    ed.subscribe(EventKinds::PLUGIN, owner, move |ed, events| {
        for e in events {
            if let EditorEvent::Plugin { id } = e
                && let Some((name, data)) = ed.plugin_event(*id)
            {
                assert_eq!(name, UI_EVENT);
                into.borrow_mut().push(data.clone());
            }
        }
        Effects::default()
    })
    .unwrap();
    seen
}

fn press(ed: &mut Editor, key: &str) -> Effects {
    ed.handle(&Event::Key(parse_key(key).unwrap()))
}

#[test]
fn keys_on_a_focused_list_reach_its_owner_only() {
    let (mut ed, main) = editor();
    let p = ed.new_owner("p").unwrap();
    let q = ed.new_owner("q").unwrap();
    let mine = events_of(&mut ed, p);
    let theirs = events_of(&mut ed, q);
    let id = ed
        .open_surface(p, SurfaceSpec::float("Files"), list(3), true)
        .unwrap();
    assert_eq!(ed.focused_surface(), Some(id));
    assert_eq!(ed.input_mode(), ModeId::SURFACE);
    assert_eq!(ed.focus(), Some(main), "the view keeps the focus");
    let shown: Vec<_> = ed.panels().collect();
    assert_eq!(shown.len(), 1);
    assert!(shown[0].focused && shown[0].panes.is_empty());
    let layout = shown[0].surface.expect("laid out");
    assert!(!layout.ops.is_empty());

    press(&mut ed, "down");
    press(&mut ed, "ret");
    let got = mine.borrow().clone();
    assert_eq!(got.len(), 2, "{got:?}");
    assert_eq!(got[0]["type"], "select");
    assert_eq!(got[0]["index"], 1);
    assert_eq!(got[0]["key"], "k1");
    assert_eq!(got[0]["panel"], id.to_raw());
    assert_eq!(got[1]["type"], "activate");
    assert_eq!(got[1]["action"], "open");
    assert!(theirs.borrow().is_empty(), "another owner sees nothing");
    let UiNode::List { selected, .. } = &ed.surface(id).unwrap().tree else {
        panic!()
    };
    assert_eq!(*selected, 1, "the core moved the selection");

    // Unbound keys go to the owner; `esc` closes the float.
    press(&mut ed, "x");
    assert_eq!(mine.borrow()[2]["type"], "key");
    assert_eq!(mine.borrow()[2]["key"], "x");
    press(&mut ed, "esc");
    assert_eq!(mine.borrow()[3]["type"], "closed");
    assert!(ed.surface(id).is_none());
    assert_eq!(ed.focused_surface(), None);
    assert_ne!(ed.input_mode(), ModeId::SURFACE);
}

#[test]
fn an_input_takes_typing_and_submits() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let seen = events_of(&mut ed, p);
    let tree = UiNode::Column {
        gap: 0,
        children: vec![
            list(2),
            UiNode::Input {
                id: "q".into(),
                value: String::new(),
                placeholder: "filter".into(),
                focused: true,
            },
        ],
    };
    let id = ed
        .open_surface(
            p,
            SurfaceSpec::dock(DockSide::Bottom, Size::Cells(8), "Search"),
            tree,
            true,
        )
        .unwrap();
    assert_eq!(ed.surface(id).unwrap().focused_widget.as_deref(), Some("q"));
    for k in ["a", "b", "backspace", "ret"] {
        press(&mut ed, k);
    }
    let got = seen.borrow().clone();
    let kinds: Vec<_> = got.iter().map(|e| e["type"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        [
            "input_changed",
            "input_changed",
            "input_changed",
            "input_submit"
        ]
    );
    assert_eq!(got[1]["value"], "ab");
    assert_eq!(got[3]["value"], "a");
    let shown = ed.panels().next().unwrap();
    assert!(
        shown.surface.unwrap().cursor.is_some(),
        "the input's cursor"
    );
    // `tab` moves the focus to the list; `esc` gives a dock's keys back.
    press(&mut ed, "tab");
    assert_eq!(
        ed.surface(id).unwrap().focused_widget.as_deref(),
        Some("files")
    );
    press(&mut ed, "esc");
    assert_eq!(ed.focused_surface(), None);
    assert!(ed.surface(id).is_some(), "a dock stays");
    assert_eq!(ed.tiles()[0].1.height, 23 - 8, "and keeps its rows");
}

#[test]
fn updates_lay_out_again_and_owners_take_their_surfaces_with_them() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let id = ed
        .open_surface(p, SurfaceSpec::float("A"), list(2), false)
        .unwrap();
    assert_eq!(ed.focused_surface(), None);
    let before = ed.panels().next().unwrap().surface.unwrap().clone();
    let rev = ed.surface(id).unwrap().revision;
    ed.update_surface(p, id, list(5)).unwrap();
    assert_eq!(ed.surface(id).unwrap().revision, rev + 1);
    let after = ed.panels().next().unwrap().surface.unwrap().clone();
    assert_ne!(before, after);
    // Another owner cannot touch it; a too-deep tree is refused.
    let q = ed.new_owner("q").unwrap();
    assert!(ed.update_surface(q, id, list(1)).is_err());
    assert!(ed.close_surface(q, id).is_err());
    let mut deep = list(1);
    for _ in 0..crate::ui::MAX_UI_DEPTH {
        deep = UiNode::Row {
            gap: 0,
            children: vec![deep],
        };
    }
    assert!(ed.update_surface(p, id, deep).is_err());
    ed.focus_surface(p, id).unwrap();
    ed.remove_owner(p);
    assert!(ed.surface(id).is_none());
    assert_eq!(ed.panels().count(), 0);
    assert_eq!(ed.focused_surface(), None);
    assert!(
        ed.open_surface(p, SurfaceSpec::float("B"), list(1), false)
            .is_err()
    );
}

#[test]
fn a_view_taking_the_focus_takes_the_keys_back() {
    let (mut ed, main) = editor();
    let p = ed.new_owner("p").unwrap();
    let id = ed
        .open_surface(
            p,
            SurfaceSpec::dock(DockSide::Left, Size::Cells(20), "Tree"),
            list(3),
            true,
        )
        .unwrap();
    let doc = ed.open(Text::from("other\n"), None);
    let other = ed.open_view(doc).unwrap();
    ed.set_focus(other).unwrap();
    assert_ne!(other, main);
    assert_eq!(ed.focused_surface(), None);
    assert!(ed.surface(id).is_some());
}

#[test]
fn panel_numbers_round_trip() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let id = ed
        .open_surface(p, SurfaceSpec::float("A"), list(1), false)
        .unwrap();
    assert_eq!(PanelId::from_raw(id.to_raw()), id);
    ed.close_surface(p, id).unwrap();
    let again = ed
        .open_surface(p, SurfaceSpec::float("A"), list(1), false)
        .unwrap();
    assert_ne!(
        again.to_raw(),
        id.to_raw(),
        "a reused slot is another number"
    );
}
