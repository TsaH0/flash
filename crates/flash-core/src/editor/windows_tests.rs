//! Stage 11b-1 T5: windows (`C-w`, `space w`), sticky `Z`, and opening
//! files in place or in a split (`g f`, `C-w f`, `C-w F`), as Helix
//! 25.07.1 (`tree.rs.txt` `find_split_in_direction` and its test;
//! `keymap-default.rs.txt`'s sticky `Z`).

use std::path::PathBuf;

use super::test_keys::{covers, press};
use super::*;
use crate::document::Timestamp;
use crate::file::{DiskState, Loaded};
use crate::{LineEnding, Range, Selection};

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(180, 81);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn loaded(s: &str) -> Loaded {
    Loaded {
        text: Text::from(s),
        bom: false,
        lone_crs: crate::lsp::lone_crs(&Text::from(s), 0..s.len()),
        crs: s.matches('\r').count(),
        line_ending: LineEnding::Lf,
        disk: DiskState {
            size: s.len() as u64,
            modified: None,
            hash: 1,
        },
    }
}

fn rect_of(ed: &Editor, v: ViewId) -> Rect {
    ed.tiles()
        .iter()
        .find(|(id, _)| *id == v)
        .map(|(_, r)| *r)
        .unwrap()
}

fn opens(ed: &mut Editor) -> Vec<(PathBuf, OpenTarget)> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Open { path, target } => Some((path, target)),
            _ => None,
        })
        .collect()
}

#[test]
fn split_close_only_and_rotate() {
    for prefix in ["C-w", "space w"] {
        let (mut ed, a) = editor("x");
        press(&mut ed, &format!("{prefix} s"));
        let b = ed.focus().unwrap();
        assert_ne!(a, b);
        assert_eq!(ed.tiles().len(), 2);
        assert!(rect_of(&ed, a).y < rect_of(&ed, b).y, "{prefix} s stacks");
        press(&mut ed, &format!("{prefix} v"));
        let c = ed.focus().unwrap();
        assert!(
            rect_of(&ed, b).x < rect_of(&ed, c).x,
            "{prefix} v: side by side"
        );
        press(&mut ed, &format!("{prefix} w"));
        assert_ne!(ed.focus(), Some(c), "rotated");
        press(&mut ed, &format!("{prefix} C-w {prefix} C-s {prefix} C-v"));
        assert_eq!(ed.tiles().len(), 5);
        press(&mut ed, &format!("{prefix} q {prefix} C-q"));
        assert_eq!(ed.tiles().len(), 3);
        press(&mut ed, &format!("{prefix} o"));
        assert_eq!(ed.tiles().len(), 1);
        press(&mut ed, &format!("{prefix} v {prefix} C-o"));
        assert_eq!(ed.tiles().len(), 1);
        if prefix == "C-w" {
            covers(
                &ed,
                &[
                    "normal C-w s",
                    "normal C-w v",
                    "normal C-w w",
                    "normal C-w C-w",
                    "normal C-w C-s",
                    "normal C-w C-v",
                    "normal C-w q",
                    "normal C-w C-q",
                    "normal C-w o",
                    "normal C-w C-o",
                ],
            );
        } else {
            covers(
                &ed,
                &[
                    "normal space w s",
                    "normal space w v",
                    "normal space w w",
                    "normal space w C-w",
                    "normal space w C-s",
                    "normal space w C-v",
                    "normal space w q",
                    "normal space w C-q",
                    "normal space w o",
                    "normal space w C-o",
                ],
            );
        }
    }
}

#[test]
fn new_scratch_documents_in_a_split() {
    let (mut ed, a) = editor("x");
    let docs = ed.documents().count();
    press(&mut ed, "C-w n s");
    let b = ed.focus().unwrap();
    assert_ne!(ed.view(b).unwrap().doc(), ed.view(a).unwrap().doc());
    assert_eq!(ed.documents().count(), docs + 1);
    assert!(rect_of(&ed, a).y < rect_of(&ed, b).y);
    press(&mut ed, "C-w n v");
    let c = ed.focus().unwrap();
    assert!(rect_of(&ed, b).x < rect_of(&ed, c).x);
    press(
        &mut ed,
        "C-w n C-s C-w n C-v space w n s space w n v space w n C-s space w n C-v",
    );
    assert_eq!(ed.documents().count(), docs + 8);
    covers(
        &ed,
        &[
            "normal C-w n s",
            "normal C-w n v",
            "normal C-w n C-s",
            "normal C-w n C-v",
            "normal space w n s",
            "normal space w n v",
            "normal space w n C-s",
            "normal space w n C-v",
        ],
    );
}

/// Helix's `find_split_in_direction` test: `| L0 | L2 |    |` over
/// `|    L1   | R0 |`.
#[test]
fn directional_focus_follows_helix() {
    let (mut ed, l0) = editor("x");
    press(&mut ed, "C-w v");
    let r0 = ed.focus().unwrap();
    ed.set_focus(l0).unwrap();
    press(&mut ed, "C-w s");
    let l1 = ed.focus().unwrap();
    ed.set_focus(l0).unwrap();
    press(&mut ed, "C-w v");
    let l2 = ed.focus().unwrap();
    let go = |ed: &mut Editor, from: ViewId, keys: &str| {
        ed.set_focus(from).unwrap();
        press(ed, keys);
        ed.focus().unwrap()
    };
    assert_eq!(go(&mut ed, l2, "C-w h"), l0);
    assert_eq!(go(&mut ed, l2, "C-w j"), l1);
    assert_eq!(go(&mut ed, l2, "C-w l"), r0);
    assert_eq!(go(&mut ed, l2, "C-w k"), l2, "none up");
    assert_eq!(go(&mut ed, l1, "C-w left"), l1);
    assert_eq!(go(&mut ed, l1, "C-w down"), l1);
    assert_eq!(go(&mut ed, l1, "C-w right"), r0);
    assert_eq!(go(&mut ed, l1, "C-w up"), l0);
    assert_eq!(go(&mut ed, l0, "C-w C-h"), l0);
    assert_eq!(go(&mut ed, l0, "C-w C-j"), l1);
    assert_eq!(go(&mut ed, l0, "C-w C-l"), l2);
    assert_eq!(go(&mut ed, l0, "C-w C-k"), l0);
    assert_eq!(go(&mut ed, r0, "space w h"), l2);
    assert_eq!(go(&mut ed, r0, "space w j"), r0);
    assert_eq!(go(&mut ed, r0, "space w l"), r0);
    assert_eq!(go(&mut ed, r0, "space w k"), r0);
    for keys in [
        "space w left",
        "space w down",
        "space w right",
        "space w up",
        "space w C-h",
        "space w C-j",
        "space w C-k",
        "space w C-l",
    ] {
        go(&mut ed, l2, keys);
    }
    covers(
        &ed,
        &[
            "normal C-w h",
            "normal C-w j",
            "normal C-w k",
            "normal C-w l",
            "normal C-w left",
            "normal C-w down",
            "normal C-w right",
            "normal C-w up",
            "normal C-w C-h",
            "normal C-w C-j",
            "normal C-w C-k",
            "normal C-w C-l",
            "normal space w h",
            "normal space w j",
            "normal space w k",
            "normal space w l",
            "normal space w left",
            "normal space w down",
            "normal space w right",
            "normal space w up",
            "normal space w C-h",
            "normal space w C-j",
            "normal space w C-k",
            "normal space w C-l",
        ],
    );
}

/// Review Focus 5: inside sticky `Z`, an unbound key neither leaves the
/// layer nor acts; `esc` leaves; it never times out.
#[test]
fn sticky_z() {
    let text: String = (0..60).map(|i| format!("{i}\n")).collect();
    let (mut ed, v) = editor(&text);
    ed.handle(&Event::Resize {
        width: 80,
        height: 10,
    });
    press(&mut ed, "Z j");
    assert_eq!(ed.view(v).unwrap().top(), 1);
    press(&mut ed, "j");
    assert_eq!(ed.view(v).unwrap().top(), 2, "still in the layer");
    let before = ed.selection(v).unwrap().clone();
    press(&mut ed, "x");
    assert_eq!(
        ed.selection(v).unwrap(),
        &before,
        "an unbound key does nothing"
    );
    press(&mut ed, "j");
    assert_eq!(ed.view(v).unwrap().top(), 3, "and the layer stays");
    // No timeout: a key long after the last still acts in the layer.
    ed.handle_at(
        &Event::Key(crate::parse_key("j").unwrap()),
        Timestamp::from_nanos(60_000_000_000),
    );
    assert_eq!(ed.view(v).unwrap().top(), 4);
    press(&mut ed, "esc j");
    assert_eq!(ed.view(v).unwrap().top(), 4, "esc left: j moves the cursor");
    assert_ne!(ed.selection(v).unwrap(), &before);
    // Every key of the layer, in normal and select mode.
    let keys = [
        "z",
        "c",
        "t",
        "b",
        "m",
        "k",
        "up",
        "j",
        "down",
        "C-b",
        "pageup",
        "C-f",
        "pagedown",
        "C-u",
        "backspace",
        "C-d",
        "space",
        "n",
        "N",
    ];
    for mode in ["", "v "] {
        // One pass per mode: `esc` leaves `Z`, and the search prompts
        // end the pending layer, so `Z` is pressed again for each.
        press(
            &mut ed,
            &format!("{mode}Z {} esc Z / l ret Z ? l ret esc", keys.join(" ")),
        );
        press(&mut ed, "esc");
    }
    covers(
        &ed,
        &[
            "normal Z z",
            "normal Z c",
            "normal Z t",
            "normal Z b",
            "normal Z m",
            "normal Z k",
            "normal Z up",
            "normal Z j",
            "normal Z down",
            "normal Z C-b",
            "normal Z pageup",
            "normal Z C-f",
            "normal Z pagedown",
            "normal Z C-u",
            "normal Z backspace",
            "normal Z C-d",
            "normal Z space",
            "normal Z n",
            "normal Z N",
            "normal Z /",
            "normal Z ?",
        ],
    );
    covers(
        &ed,
        &[
            "select Z z",
            "select Z c",
            "select Z t",
            "select Z b",
            "select Z m",
            "select Z k",
            "select Z up",
            "select Z j",
            "select Z down",
            "select Z C-b",
            "select Z pageup",
            "select Z C-f",
            "select Z pagedown",
            "select Z C-u",
            "select Z backspace",
            "select Z C-d",
            "select Z space",
            "select Z n",
            "select Z N",
            "select Z /",
            "select Z ?",
        ],
    );
}

#[test]
fn sticky_layers_in_the_config() {
    let mut ed = Editor::new(80, 10);
    ed.load_config(
        "test",
        Some("[keys.normal]\n\"Y\" = { sticky = true }\n\"Y l\" = \"move-right\"\n"),
    );
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("abcdef"), None);
    let v = ed.open_view(doc).unwrap();
    press(&mut ed, "Y l l l esc");
    assert_eq!(ed.selection(v).unwrap().primary().span(), 3..4);
    ed.load_config("test", Some("[keys.normal]\n\"Y\" = { sticky = 1 }\n"));
    assert_eq!(ed.config_errors().len(), 1, "{:?}", ed.config_errors());
}

#[test]
fn g_f_opens_the_path_in_place() {
    let mut ed = Editor::new(80, 10);
    let doc = ed.open(
        Text::from("see src/a.rs here"),
        Some(PathBuf::from("/p/notes.txt")),
    );
    let v = ed.open_view(doc).unwrap();
    ed.set_selection(v, Selection::single(Range::new(4, 5)))
        .unwrap();
    press(&mut ed, "g f");
    let want = PathBuf::from("/p/src/a.rs");
    assert_eq!(
        opens(&mut ed),
        [(
            want.clone(),
            OpenTarget {
                origin: Some(v),
                place: Place::Focused,
                at: None,
                visit: None,
            }
        )]
    );
    ed.opened_at(
        want.clone(),
        OpenTarget {
            origin: Some(v),
            place: Place::Focused,
            at: None,
            visit: None,
        },
        Ok(loaded("fn a() {}\n")),
    );
    let shown = ed.focus().unwrap();
    assert_eq!(
        ed.view(shown).unwrap().doc(),
        ed.documents()
            .find(|(_, d)| d.path() == Some(want.as_path()))
            .unwrap()
            .0
    );
    assert_eq!(ed.tiles().len(), 1, "in place");
    // A URL is not opened (class P: local files only).
    let doc2 = ed.open(Text::from("https://example.com/x"), None);
    let v2 = ed.open_view(doc2).unwrap();
    ed.set_selection(v2, Selection::single(Range::new(0, 21)))
        .unwrap();
    press(&mut ed, "v g f");
    assert!(opens(&mut ed).is_empty());
    assert!(ed.message().contains("URL"), "{}", ed.message());
    covers(&ed, &["normal g f", "select g f"]);
}

#[test]
fn review_a_late_g_f_opens_in_the_pane_that_asked() {
    // Owner review 4: `g f` in the left pane, the focus moved to the
    // right one before the file loaded, and the file replaced the right
    // pane. It goes to the pane that asked; the focus stays put.
    let (mut ed, left) = editor("b.txt");
    ed.set_selection(left, Selection::single(Range::new(0, 5)))
        .unwrap();
    press(&mut ed, "g f");
    let (path, target) = opens(&mut ed).pop().expect("an open");
    press(&mut ed, "C-w v");
    let right = ed.focus().unwrap();
    assert_ne!(right, left);
    let right_doc = ed.view(right).unwrap().doc();
    ed.opened_at(path.clone(), target, Ok(loaded("B\n")));
    assert_eq!(ed.focus(), Some(right), "the focus stays");
    assert_eq!(ed.view(right).unwrap().doc(), right_doc, "right unchanged");
    let b = ed
        .documents()
        .find(|(_, d)| d.path() == Some(path.as_path()))
        .unwrap()
        .0;
    let shown: Vec<DocumentId> = ed
        .tiles()
        .iter()
        .map(|&(v, _)| ed.view(v).unwrap().doc())
        .collect();
    assert_eq!(shown.len(), 2);
    assert!(shown.contains(&b), "b.txt is in the left pane: {shown:?}");
}

#[test]
fn review_one_file_by_two_spellings_is_one_document() {
    // Owner review 4: a file opened by its absolute path, then by a
    // relative one, became a second document without the first's edits.
    let (mut ed, _) = editor("");
    ed.set_working_dir(Some(PathBuf::from("/work")));
    let abs = PathBuf::from("/work/a.txt");
    ed.opened(abs.clone(), Ok(loaded("A\n")));
    let a = ed.view(ed.focus().unwrap()).unwrap().doc();
    press(&mut ed, "i x esc");
    let count = |ed: &Editor| {
        ed.documents()
            .filter(|(_, d)| d.path().is_some_and(|p| p.ends_with("a.txt")))
            .count()
    };
    ed.opened(PathBuf::from("./a.txt"), Ok(loaded("A\n")));
    assert_eq!(count(&ed), 1, "one document");
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc(), a);
    assert_eq!(ed.document(a).unwrap().text().to_string(), "xA\n");
    // `g f` finds it too, with no load.
    let notes = ed.open(Text::from("a.txt"), Some(PathBuf::from("notes.txt")));
    let v = ed.open_view(notes).unwrap();
    ed.set_selection(v, Selection::single(Range::new(0, 5)))
        .unwrap();
    press(&mut ed, "g f");
    assert!(opens(&mut ed).is_empty(), "already open");
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc(), a);
}

#[test]
fn ctrl_w_f_opens_in_a_split() {
    for (keys, vertical) in [
        ("C-w f", false),
        ("C-w F", true),
        ("space w f", false),
        ("space w F", true),
    ] {
        let mut ed = Editor::new(180, 81);
        let doc = ed.open(Text::from("b.txt"), None);
        let a = ed.open_view(doc).unwrap();
        ed.set_selection(a, Selection::single(Range::new(0, 5)))
            .unwrap();
        press(&mut ed, keys);
        let target = OpenTarget {
            origin: Some(a),
            place: Place::Split { vertical },
            at: None,
            visit: None,
        };
        assert_eq!(opens(&mut ed), [(PathBuf::from("b.txt"), target)], "{keys}");
        ed.opened_at(PathBuf::from("b.txt"), target, Ok(loaded("B\n")));
        assert_eq!(ed.tiles().len(), 2, "{keys}");
        let new = ed.focus().unwrap();
        assert_ne!(new, a);
        let (ra, rn) = (rect_of(&ed, a), rect_of(&ed, new));
        if vertical {
            assert!(
                ra.x < rn.x && ra.y == rn.y,
                "{keys}: side by side, the origin left"
            );
        } else {
            assert!(
                ra.y < rn.y && ra.x == rn.x,
                "{keys}: stacked, the origin above"
            );
        }
        assert_eq!(ed.view(a).unwrap().doc(), doc, "the origin is unchanged");
        match keys {
            "C-w f" => covers(&ed, &["normal C-w f"]),
            "C-w F" => covers(&ed, &["normal C-w F"]),
            "space w f" => covers(&ed, &["normal space w f"]),
            _ => covers(&ed, &["normal space w F"]),
        }
    }
}

#[test]
fn a_focus_change_while_loading_keeps_the_focus() {
    let (mut ed, a) = editor("b.txt");
    press(&mut ed, "C-w v");
    let b = ed.focus().unwrap();
    ed.set_focus(a).unwrap();
    ed.set_selection(a, Selection::single(Range::new(0, 5)))
        .unwrap();
    press(&mut ed, "C-w f");
    let (path, target) = opens(&mut ed).pop().unwrap();
    ed.set_focus(b).unwrap();
    ed.opened_at(path, target, Ok(loaded("B\n")));
    assert_eq!(ed.tiles().len(), 3, "a was split");
    assert_eq!(ed.focus(), Some(b), "the focus stays where the user put it");
    let new = ed
        .tiles()
        .iter()
        .map(|&(v, _)| v)
        .find(|&v| v != a && v != b)
        .unwrap();
    assert!(
        rect_of(&ed, a).y < rect_of(&ed, new).y,
        "the file shows beside a, below it"
    );
}

#[test]
fn the_origin_closed_while_loading() {
    let (mut ed, a) = editor("b.txt");
    press(&mut ed, "C-w v");
    let b = ed.focus().unwrap();
    ed.set_focus(a).unwrap();
    ed.set_selection(a, Selection::single(Range::new(0, 5)))
        .unwrap();
    press(&mut ed, "C-w F");
    let (path, target) = opens(&mut ed).pop().unwrap();
    ed.close_view(a).unwrap();
    ed.opened_at(path, target, Ok(loaded("B\n")));
    assert_eq!(ed.tiles().len(), 2, "the focused view was split instead");
    let new = ed.focus().unwrap();
    assert!(rect_of(&ed, b).x < rect_of(&ed, new).x);
}

#[test]
fn an_open_file_needs_no_request() {
    let mut ed = Editor::new(180, 81);
    let other = ed.open(Text::from("B"), Some(PathBuf::from("/p/b.txt")));
    let doc = ed.open(Text::from("b.txt"), Some(PathBuf::from("/p/a.txt")));
    let a = ed.open_view(doc).unwrap();
    ed.set_selection(a, Selection::single(Range::new(0, 5)))
        .unwrap();
    press(&mut ed, "C-w f");
    assert!(opens(&mut ed).is_empty());
    assert_eq!(ed.tiles().len(), 2);
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc(), other);
}

/// Every window key in select mode (Helix's select mode inherits the
/// window layer), each pressed from select mode.
#[test]
fn window_keys_in_select_mode() {
    let (mut ed, _) = editor("b.txt");
    let keys = [
        "w", "C-w", "s", "C-s", "v", "C-v", "f", "F", "q", "C-q", "o", "C-o", "h", "C-h", "left",
        "j", "C-j", "down", "k", "C-k", "up", "l", "C-l", "right", "n s", "n C-s", "n v", "n C-v",
    ];
    for prefix in ["C-w", "space w"] {
        for k in keys {
            press(&mut ed, &format!("esc v {prefix} {k}"));
            ed.take_requests();
        }
        press(&mut ed, &format!("esc {prefix} o"));
        assert_eq!(ed.tiles().len(), 1, "{prefix} o left one tile");
    }
    covers(
        &ed,
        &[
            "select C-w w",
            "select C-w C-w",
            "select C-w s",
            "select C-w C-s",
            "select C-w v",
            "select C-w C-v",
            "select C-w f",
            "select C-w F",
            "select C-w q",
            "select C-w C-q",
            "select C-w o",
            "select C-w C-o",
            "select C-w h",
            "select C-w C-h",
            "select C-w left",
            "select C-w j",
            "select C-w C-j",
            "select C-w down",
            "select C-w k",
            "select C-w C-k",
            "select C-w up",
            "select C-w l",
            "select C-w C-l",
            "select C-w right",
            "select C-w n s",
            "select C-w n C-s",
            "select C-w n v",
            "select C-w n C-v",
        ],
    );
    covers(
        &ed,
        &[
            "select space w w",
            "select space w C-w",
            "select space w s",
            "select space w C-s",
            "select space w v",
            "select space w C-v",
            "select space w f",
            "select space w F",
            "select space w q",
            "select space w C-q",
            "select space w o",
            "select space w C-o",
            "select space w h",
            "select space w C-h",
            "select space w left",
            "select space w j",
            "select space w C-j",
            "select space w down",
            "select space w k",
            "select space w C-k",
            "select space w up",
            "select space w l",
            "select space w C-l",
            "select space w right",
            "select space w n s",
            "select space w n C-s",
            "select space w n v",
            "select space w n C-v",
        ],
    );
}
