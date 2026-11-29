//! Stage 13c-2 D4: status-line segments.

use std::cell::Cell;
use std::rc::Rc;

use super::*;

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

/// An editor on "abc def\n" with segment `s` counting its calls.
fn counted() -> (Editor, Rc<Cell<u32>>, Owner) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc def\n"), None);
    ed.open_view(doc).unwrap();
    let p = ed.new_owner("p").unwrap();
    let calls = Rc::new(Cell::new(0));
    let c = calls.clone();
    ed.add_segment("s", p, move |ed, v| {
        c.set(c.get() + 1);
        let doc = ed.view_document(v)?.1;
        Some(format!("rev {}", doc.revision().get()))
    })
    .unwrap();
    ed.flush_events();
    (ed, calls, p)
}

#[test]
fn a_segment_is_made_again_only_when_its_view_revision_or_mode_moved() {
    let (mut ed, calls, _) = counted();
    assert_eq!(calls.get(), 1);
    assert_eq!(ed.segment_texts().collect::<Vec<_>>(), ["rev 0"]);
    // Moving the cursor changes none of them.
    press(&mut ed, "l l w b");
    assert_eq!(calls.get(), 1, "not once per key");
    // A mode change does; so does each edit.
    press(&mut ed, "i");
    assert_eq!(calls.get(), 2);
    press(&mut ed, "x y");
    assert_eq!(calls.get(), 4);
    assert_eq!(ed.segment_texts().collect::<Vec<_>>(), ["rev 2"]);
}

#[test]
fn a_segment_name_is_its_owners_and_goes_with_it() {
    let (mut ed, _, p) = counted();
    let q = ed.new_owner("q").unwrap();
    assert_eq!(
        ed.add_segment("s", q, |_, _| None),
        Err(SegmentError::Taken("s".into()))
    );
    // A long text is cut to the cap; control characters become spaces.
    ed.add_segment("s", p, |_, _| Some(format!("a\tb{}", "x".repeat(100))))
        .unwrap();
    ed.flush_events();
    let text = ed.segment_texts().next().unwrap().to_owned();
    assert!(text.starts_with("a b"), "{text:?}");
    assert_eq!(text.chars().count(), MAX_SEGMENT_CELLS);
    ed.remove_owner(p);
    assert_eq!(ed.segment_texts().count(), 0);
}
