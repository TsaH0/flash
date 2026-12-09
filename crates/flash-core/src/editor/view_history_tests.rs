//! The 11b follow-up: swapping and transposing views (`C-w H J K L`,
//! `C-w t`) and the tile's document history (`g a`, `g m`), as Helix
//! 25.07.1 (`tree.rs.txt` `swap_split_in_direction`, `transpose`;
//! `editor.rs.txt` `switch`, `view.rs.txt` `docs_access_history`,
//! `last_modified_docs`).

use super::test_keys::{covers, press};
use super::*;

fn rect_of(ed: &Editor, v: ViewId) -> Rect {
    ed.tiles()
        .iter()
        .find(|(id, _)| *id == v)
        .map(|(_, r)| *r)
        .unwrap()
}

fn shown(ed: &Editor) -> DocumentId {
    ed.view(ed.focus().unwrap()).unwrap().doc()
}

/// `C-w H J K L` swap the focused view with its neighbour, the focus
/// staying with it; at an edge nothing happens.
#[test]
fn swapping_views() {
    for (mode, prefix) in [
        ("normal", "C-w"),
        ("normal", "space w"),
        ("select", "C-w"),
        ("select", "space w"),
    ] {
        let mut ed = Editor::new(180, 81);
        let doc = ed.open(Text::from("x"), None);
        let a = ed.open_view(doc).unwrap();
        // Each view starts in normal mode: enter select mode each time.
        let select = if mode == "select" { "esc v " } else { "" };
        let run = |ed: &mut Editor, k: &str| press(ed, &format!("{select}{prefix} {k}"));
        run(&mut ed, "v");
        let b = ed.focus().unwrap();
        assert!(rect_of(&ed, a).x < rect_of(&ed, b).x);
        run(&mut ed, "H");
        assert_eq!(ed.focus(), Some(b), "{mode} {prefix} H keeps the focus");
        assert!(rect_of(&ed, b).x < rect_of(&ed, a).x, "{mode} {prefix} H");
        run(&mut ed, "H");
        assert!(rect_of(&ed, b).x < rect_of(&ed, a).x, "at the edge");
        run(&mut ed, "L");
        assert!(rect_of(&ed, a).x < rect_of(&ed, b).x, "{mode} {prefix} L");
        // Stack c below b, then swap them.
        run(&mut ed, "s");
        let c = ed.focus().unwrap();
        assert!(rect_of(&ed, b).y < rect_of(&ed, c).y);
        run(&mut ed, "K");
        assert_eq!(ed.focus(), Some(c));
        assert!(rect_of(&ed, c).y < rect_of(&ed, b).y, "{mode} {prefix} K");
        run(&mut ed, "J");
        assert!(rect_of(&ed, b).y < rect_of(&ed, c).y, "{mode} {prefix} J");
        assert_eq!(ed.tiling.leaves(), [a, b, c]);
        // Left of c (in the right column) is a, which swaps across.
        run(&mut ed, "H");
        assert_eq!(ed.tiling.leaves(), [c, b, a]);
        assert_eq!(ed.focus(), Some(c));
        match (mode, prefix) {
            ("normal", "C-w") => covers(
                &ed,
                &[
                    "normal C-w H",
                    "normal C-w J",
                    "normal C-w K",
                    "normal C-w L",
                ],
            ),
            ("normal", _) => covers(
                &ed,
                &[
                    "normal space w H",
                    "normal space w J",
                    "normal space w K",
                    "normal space w L",
                ],
            ),
            ("select", "C-w") => covers(
                &ed,
                &[
                    "select C-w H",
                    "select C-w J",
                    "select C-w K",
                    "select C-w L",
                ],
            ),
            _ => covers(
                &ed,
                &[
                    "select space w H",
                    "select space w J",
                    "select space w K",
                    "select space w L",
                ],
            ),
        }
    }
}

/// `C-w t` turns columns into rows and back; only the container holding
/// the focused view flips.
#[test]
fn transposing_views() {
    for (mode, prefix) in [
        ("normal", "C-w"),
        ("normal", "space w"),
        ("select", "C-w"),
        ("select", "space w"),
    ] {
        let mut ed = Editor::new(180, 81);
        let doc = ed.open(Text::from("x"), None);
        let a = ed.open_view(doc).unwrap();
        let select = if mode == "select" { "esc v " } else { "" };
        let run = |ed: &mut Editor, k: &str| press(ed, &format!("{select}{prefix} {k}"));
        run(&mut ed, "t");
        assert_eq!(ed.tiles().len(), 1, "alone: nothing to flip");
        run(&mut ed, "v");
        let b = ed.focus().unwrap();
        run(&mut ed, "t");
        assert_eq!(rect_of(&ed, a).x, rect_of(&ed, b).x, "{mode} {prefix} t");
        assert!(rect_of(&ed, a).y < rect_of(&ed, b).y);
        assert_eq!(ed.focus(), Some(b));
        run(&mut ed, "C-t");
        assert_eq!(rect_of(&ed, a).y, rect_of(&ed, b).y, "{mode} {prefix} C-t");
        assert!(rect_of(&ed, a).x < rect_of(&ed, b).x);
        // a | (b over c): flipping from c turns b and c side by side,
        // and a keeps the full height.
        run(&mut ed, "s");
        let c = ed.focus().unwrap();
        let height = rect_of(&ed, a).height;
        run(&mut ed, "t");
        assert_eq!(rect_of(&ed, a).height, height);
        assert_eq!(rect_of(&ed, b).height, height);
        assert!(rect_of(&ed, b).x < rect_of(&ed, c).x);
        match (mode, prefix) {
            ("normal", "C-w") => covers(&ed, &["normal C-w t", "normal C-w C-t"]),
            ("normal", _) => covers(&ed, &["normal space w t", "normal space w C-t"]),
            ("select", "C-w") => covers(&ed, &["select C-w t", "select C-w C-t"]),
            _ => covers(&ed, &["select space w t", "select space w C-t"]),
        }
    }
}

/// `g a` goes back to the document the tile showed last, and again comes
/// back; the history is the tile's and skips closed documents.
#[test]
fn last_accessed_file() {
    for mode in ["normal", "select"] {
        let mut ed = Editor::new(80, 24);
        let a = ed.open(Text::from("A"), None);
        let b = ed.open(Text::from("B"), None);
        let c = ed.open(Text::from("C"), None);
        ed.open_view(a).unwrap();
        // A view starts in normal mode; `esc` leaves select mode.
        let select = if mode == "select" { "v " } else { "" };
        press(&mut ed, &format!("{select}g a"));
        assert_eq!(ed.message(), "no last accessed buffer");
        assert_eq!(shown(&ed), a);
        press(&mut ed, "esc g n");
        assert_eq!(shown(&ed), b);
        press(&mut ed, &format!("{select}g a"));
        assert_eq!(shown(&ed), a, "{mode} g a");
        press(&mut ed, &format!("{select}g a"));
        assert_eq!(shown(&ed), b, "{mode} g a comes back");
        press(&mut ed, "esc g n");
        assert_eq!(shown(&ed), c);
        press(&mut ed, "g a");
        assert_eq!(shown(&ed), b);
        // C's view is off screen now; closing C drops it from the history.
        ed.close_document(c).unwrap();
        let fx = press(&mut ed, "g");
        let fx = press(&mut ed, "a");
        assert_eq!(shown(&ed), a, "skips the closed document: {}", ed.message());
        // Another tile has its own history.
        press(&mut ed, "C-w v");
        press(&mut ed, "g a");
        assert_eq!(ed.message(), "no last accessed buffer");
        assert_eq!(shown(&ed), a);
        covers(
            &ed,
            &[if mode == "normal" {
                "normal g a"
            } else {
                "select g a"
            }],
        );
    }
}

/// `g m` goes to the document the tile last left after editing it.
#[test]
fn last_modified_file() {
    for mode in ["normal", "select"] {
        let mut ed = Editor::new(80, 24);
        let a = ed.open(Text::from("A"), None);
        let b = ed.open(Text::from("B"), None);
        ed.open_view(a).unwrap();
        let select = if mode == "select" { "v " } else { "" };
        press(&mut ed, &format!("{select}g m"));
        assert_eq!(ed.message(), "no last modified buffer");
        // Leaving an unedited document records nothing.
        press(&mut ed, "esc g n");
        assert_eq!(shown(&ed), b);
        press(&mut ed, &format!("{select}g m"));
        assert_eq!(ed.message(), "no last modified buffer");
        press(&mut ed, "esc g p");
        assert_eq!(shown(&ed), a);
        press(&mut ed, "i x esc g n");
        assert_eq!(shown(&ed), b);
        press(&mut ed, &format!("{select}g m"));
        assert_eq!(shown(&ed), a, "{mode} g m");
        // B was not edited, so A is still the last modified: nothing else.
        press(&mut ed, &format!("esc {select}g m"));
        assert_eq!(shown(&ed), a);
        assert_eq!(ed.message(), "no last modified buffer");
        // Edit B and leave it: it is the latest.
        press(&mut ed, "esc g n i y esc g p");
        assert_eq!(shown(&ed), a);
        press(&mut ed, "g m");
        assert_eq!(shown(&ed), b);
        press(&mut ed, "g m");
        assert_eq!(shown(&ed), a, "the one before");
        covers(
            &ed,
            &[if mode == "normal" {
                "normal g m"
            } else {
                "select g m"
            }],
        );
    }
}
