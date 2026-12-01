//! Stage 11b-2 T5: diagnostic jumps (`] d`, `[ d`, `] D`, `[ D`), as
//! Helix 25.07.1's `goto_*_diag` (`commands.rs.txt:3925-3998`).

use super::lsp_tests::{attached_editor, batch};
use super::test_keys::{covers, press};
use super::*;
use crate::lsp::Severity;
use crate::{Range, Selection};

/// `aaaa bbbb cccc dddd` with diagnostics on `bbbb` and `dddd`.
fn diagnosed() -> (Editor, ViewId) {
    let (mut ed, doc, v) = attached_editor("aaaa bbbb cccc dddd\n");
    let items = [
        (15, 19, Severity::Warning, "d"),
        (5, 9, Severity::Error, "b"),
    ];
    let b = batch(&ed, doc, 7, &items);
    assert!(ed.lsp_diagnostics(b).markers);
    (ed, v)
}

fn at(ed: &mut Editor, v: ViewId, a: usize, h: usize) {
    ed.set_selection(v, Selection::single(Range::new(a, h)))
        .unwrap();
}

fn selection(ed: &Editor, v: ViewId) -> (usize, usize) {
    let r = ed.selection(v).unwrap().primary();
    (r.anchor(), r.head())
}

#[test]
fn next_and_previous_from_the_cursor() {
    let (mut ed, v) = diagnosed();
    at(&mut ed, v, 0, 1);
    press(&mut ed, "] d");
    assert_eq!(selection(&ed, v), (5, 9), "the first starting after");
    press(&mut ed, "] d");
    assert_eq!(selection(&ed, v), (15, 19));
    press(&mut ed, "] d");
    assert_eq!(selection(&ed, v), (15, 19), "none after: no wrap");
    at(&mut ed, v, 12, 13);
    press(&mut ed, "[ d");
    assert_eq!(selection(&ed, v), (9, 5), "selected end to start");
    press(&mut ed, "[ d");
    assert_eq!(selection(&ed, v), (9, 5), "none before");
    covers(&ed, &["normal ] d", "normal [ d"]);
}

#[test]
fn first_and_last() {
    let (mut ed, v) = diagnosed();
    at(&mut ed, v, 12, 13);
    press(&mut ed, "[ D");
    assert_eq!(selection(&ed, v), (5, 9));
    press(&mut ed, "] D");
    assert_eq!(selection(&ed, v), (15, 19));
    covers(&ed, &["normal [ D", "normal ] D"]);
}

#[test]
fn select_mode_selects_the_diagnostic() {
    let (mut ed, v) = diagnosed();
    at(&mut ed, v, 0, 1);
    press(&mut ed, "v ] d");
    assert_eq!(selection(&ed, v), (5, 9), "Helix sets the selection");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND);
    press(&mut ed, "] d [ d");
    assert_eq!(
        selection(&ed, v),
        (19, 15),
        "from inside dddd, its own start is before the cursor (Helix)"
    );
    press(&mut ed, "] D [ D");
    assert_eq!(selection(&ed, v), (5, 9));
    covers(
        &ed,
        &["select ] d", "select [ d", "select ] D", "select [ D"],
    );
}

#[test]
fn no_diagnostics_no_change() {
    let (mut ed, _doc, v) = attached_editor("aaaa bbbb\n");
    at(&mut ed, v, 2, 3);
    let before = ed.message().to_owned();
    for keys in ["] d", "[ d", "] D", "[ D"] {
        press(&mut ed, keys);
        assert_eq!(selection(&ed, v), (2, 3), "{keys}");
        assert_eq!(ed.message(), before, "{keys}: no message (Helix)");
    }
}

/// Review of 13e: a document's diagnostics changing is an event, delivered
/// at once when the frontend hands a batch over (no key need follow): a
/// new batch, an empty one, and a server stopping all say so; a batch that
/// changes nothing does not.
#[test]
fn diagnostics_changing_is_an_event_delivered_at_once() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let (mut ed, doc, _) = attached_editor("aaaa bbbb\n");
    let seen: Rc<RefCell<Vec<DocumentId>>> = Rc::default();
    let o = ed.new_owner("p").unwrap();
    let got = Rc::clone(&seen);
    ed.subscribe(EventKinds::DIAGNOSTICS, o, move |_, events| {
        for e in events {
            if let EditorEvent::DiagnosticsChanged { doc } = e {
                got.borrow_mut().push(*doc);
            }
        }
        Effects::default()
    })
    .unwrap();
    let b = batch(&ed, doc, 7, &[(5, 9, Severity::Error, "b")]);
    ed.lsp_diagnostics(b);
    assert_eq!(*seen.borrow(), [doc], "delivered with no flush after");
    let b = batch(&ed, doc, 7, &[]);
    ed.lsp_diagnostics(b);
    assert_eq!(seen.borrow().len(), 2, "cleared by an empty batch");
    let b = batch(&ed, doc, 7, &[]);
    ed.lsp_diagnostics(b);
    assert_eq!(seen.borrow().len(), 2, "nothing changed: no event");
    let b = batch(&ed, doc, 7, &[(0, 4, Severity::Hint, "a")]);
    ed.lsp_diagnostics(b);
    ed.lsp_stopped(doc, 7);
    assert_eq!(seen.borrow().len(), 4, "a stopped server clears them");
    // Not part of `all`: asked for by name.
    assert!(!EventKinds::ALL.contains(EventKinds::DIAGNOSTICS));
}

#[test]
fn line_diagnostics_picks_highest_severity_and_counts_per_line() {
    let (mut ed, doc, _) = attached_editor("let x = 1;\nlet y = 2;\n");
    let items = [
        (4, 5, Severity::Warning, "unused variable `x`"),
        (8, 9, Severity::Error, "mismatched types\nexpected u32"),
        (15, 16, Severity::Info, "consider const"),
    ];
    let b = batch(&ed, doc, 7, &items);
    ed.lsp_diagnostics(b);
    let map = ed.line_diagnostics(doc, 0..2);
    let line0 = map.get(&0).expect("line 0 diagnostic");
    assert_eq!(line0.severity, Severity::Error);
    assert_eq!(line0.message, "mismatched types");
    assert_eq!(line0.count, 2);
    let line1 = map.get(&1).expect("line 1 diagnostic");
    assert_eq!(line1.severity, Severity::Info);
    assert_eq!(line1.count, 1);
}
