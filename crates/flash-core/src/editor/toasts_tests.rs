//! Stage 13c-2 D3: toasts.

use std::time::Duration;

use super::*;

fn ms(n: u64) -> Timestamp {
    Timestamp::from_nanos(n * 1_000_000)
}

fn texts(ed: &Editor) -> Vec<&str> {
    ed.toasts().iter().map(|t| &*t.text).collect()
}

#[test]
fn toasts_expire_on_the_editors_clock_and_keep_three() {
    let mut ed = Editor::new(80, 24);
    let p = ed.new_owner("p").unwrap();
    ed.toast(p, "a", None, None, None).unwrap();
    ed.toast(p, "b", Some(Duration::from_millis(100)), None, None)
        .unwrap();
    assert_eq!(ed.deadline(), Some(ms(100)));
    ed.toast(p, "c", None, None, None).unwrap();
    ed.toast(p, "d", None, None, None).unwrap();
    assert_eq!(texts(&ed), ["b", "c", "d"], "the oldest goes");
    let fx = ed.tick_at(ms(100));
    assert!(fx.needs_redraw());
    assert_eq!(texts(&ed), ["c", "d"]);
    ed.tick_at(ms(2_999));
    assert_eq!(texts(&ed), ["c", "d"]);
    ed.tick_at(ms(3_000));
    assert!(ed.toasts().is_empty());
    assert_eq!(ed.deadline(), None);
}

#[test]
fn a_toast_is_replaced_by_its_id_by_its_owner_only() {
    let mut ed = Editor::new(80, 24);
    let p = ed.new_owner("p").unwrap();
    let q = ed.new_owner("q").unwrap();
    let (id, _) = ed.toast(p, "1/3", None, None, None).unwrap();
    ed.tick_at(ms(2_000));
    let (again, _) = ed.toast(p, "2/3", None, None, Some(id)).unwrap();
    assert_eq!(again, id, "progress in place");
    assert_eq!(texts(&ed), ["2/3"]);
    ed.tick_at(ms(4_000));
    assert_eq!(texts(&ed), ["2/3"], "its clock started again");
    // Another owner's id makes a new toast.
    let (other, _) = ed.toast(q, "mine", None, None, Some(id)).unwrap();
    assert_ne!(other, id);
    assert_eq!(texts(&ed), ["2/3", "mine"]);
    // An unload drops the owner's toasts.
    ed.remove_owner(p);
    assert_eq!(texts(&ed), ["mine"]);
}

#[test]
fn a_toast_is_one_short_line_for_at_most_a_minute() {
    let mut ed = Editor::new(80, 24);
    let p = ed.new_owner("p").unwrap();
    assert_eq!(ed.toast(p, "a\nb", None, None, None), Err(ToastError::Text));
    assert_eq!(
        ed.toast(p, &"x".repeat(MAX_TOAST_BYTES + 1), None, None, None),
        Err(ToastError::Text)
    );
    assert_eq!(
        ed.toast(
            p,
            "a",
            Some(TOAST_MAX + Duration::from_millis(1)),
            None,
            None
        ),
        Err(ToastError::Duration)
    );
    assert!(ed.toasts().is_empty());
}
