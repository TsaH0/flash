//! The pending-key state.

use std::cell::RefCell;
use std::rc::Rc;

use super::*;

fn ms(n: u64) -> Timestamp {
    Timestamp::from_nanos(n * 1_000_000)
}

/// An editor recording the `pending` events it delivers.
fn watched() -> (Editor, Rc<RefCell<Vec<bool>>>) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc\n"), None);
    ed.open_view(doc).unwrap();
    let seen = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    let p = ed.new_owner("p").unwrap();
    ed.subscribe(EventKinds::PENDING, p, move |_, events| {
        for e in events {
            if let EditorEvent::Pending { active } = e {
                s.borrow_mut().push(*active);
            }
        }
        Effects::default()
    })
    .unwrap();
    (ed, seen)
}

fn key_at(ed: &mut Editor, at: Timestamp, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle_at(&Event::Key(k), at);
    }
}

#[test]
fn a_prefix_lists_its_continuations_with_their_commands() {
    let (mut ed, _) = watched();
    assert_eq!(ed.pending_keys(), None);
    key_at(&mut ed, ms(0), "space");
    let p = ed.pending_keys().unwrap();
    assert_eq!(p.keys, parse_sequence("space").unwrap().to_vec());
    let f = p
        .next
        .iter()
        .find(|c| c.key == parse_key("f").unwrap())
        .expect("space f");
    assert_eq!(
        f.command.as_ref().map(|(n, _)| n.as_str()),
        Some("picker-files")
    );
    assert!(!f.prefix);
    assert_eq!(f.arg, None);
    ed.bind_keys(
        Owner::CONFIG,
        ModeId::NORMAL,
        &[("space f", "picker-files here")],
    )
    .unwrap();
    key_at(&mut ed, ms(0), "esc space");
    let p = ed.pending_keys().unwrap();
    let f = p.next.iter().find(|c| c.key == parse_key("f").unwrap());
    assert_eq!(f.unwrap().arg.as_deref(), Some("here"));
    // `g` alone is a prefix in normal mode.
    key_at(&mut ed, ms(0), "esc g");
    let p = ed.pending_keys().unwrap();
    assert!(p.next.iter().any(|c| c.key == parse_key("g").unwrap()));
}

#[test]
fn a_pending_event_comes_after_the_wait_follows_the_prefix_and_ends() {
    let (mut ed, seen) = watched();
    key_at(&mut ed, ms(0), "space");
    assert_eq!(ed.deadline(), Some(ms(500)));
    ed.tick_at(ms(499));
    assert!(seen.borrow().is_empty());
    ed.tick_at(ms(500));
    assert_eq!(*seen.borrow(), [true]);
    // Once shown it is sent again at once as it grows, then ends.
    key_at(&mut ed, ms(600), "w");
    assert_eq!(*seen.borrow(), [true, true]);
    key_at(&mut ed, ms(700), "esc");
    assert_eq!(*seen.borrow(), [true, true, false]);
    assert_eq!(ed.pending_keys(), None);
    // A sequence finished before the wait sends nothing.
    key_at(&mut ed, ms(1_000), "g g");
    ed.tick_at(ms(3_000));
    assert_eq!(seen.borrow().len(), 3);
    // The wait is an option.
    ed.set_option_text(Scope::Global, "which-key-ms", "50")
        .unwrap();
    key_at(&mut ed, ms(4_000), "space");
    assert_eq!(ed.deadline(), Some(ms(4_050)));
}

/// The list of what may follow is read at leisure: the sequence goes on
/// after `sequence-timeout-ms` while it is shown, and only then.
#[test]
fn a_shown_sequence_does_not_time_out() {
    let (mut ed, seen) = watched();
    key_at(&mut ed, ms(0), "space");
    ed.tick_at(ms(500));
    assert_eq!(*seen.borrow(), [true]);
    key_at(&mut ed, ms(5_000), "w");
    assert_eq!(ed.pending_keys().map(|p| p.keys.len()), Some(2));
    key_at(&mut ed, ms(20_000), "esc");
    assert_eq!(*seen.borrow(), [true, true, false]);
    // Not shown, it is dropped as before.
    ed.set_option_text(Scope::Global, "which-key-ms", "60000")
        .unwrap();
    key_at(&mut ed, ms(30_000), "space");
    key_at(&mut ed, ms(31_500), "g");
    assert_eq!(ed.pending_keys().map(|p| p.keys.len()), Some(1));
}

#[test]
fn nothing_is_timed_without_a_hook() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc\n"), None);
    ed.open_view(doc).unwrap();
    key_at(&mut ed, ms(0), "space");
    assert_eq!(ed.deadline(), None);
}
