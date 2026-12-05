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

#[test]
fn leveled_toasts_record_history_and_respect_custom_limits() {
    let mut ed = Editor::new(80, 24);
    ed.set_option_text(Scope::Global, "toast-max", "2").unwrap();
    ed.set_option_text(Scope::Global, "toast-timeout-ms", "1500")
        .unwrap();
    ed.toast_level(
        Owner::BUILTIN,
        ToastLevel::Success,
        Some("Build"),
        "compiled cleanly",
        None,
        None,
    )
    .unwrap();
    ed.toast_level(
        Owner::BUILTIN,
        ToastLevel::Warning,
        Some("LSP"),
        "2 warnings",
        None,
        None,
    )
    .unwrap();
    ed.toast_level(
        Owner::BUILTIN,
        ToastLevel::Error,
        Some("LSP"),
        "1 error",
        None,
        None,
    )
    .unwrap();
    assert_eq!(texts(&ed), ["2 warnings", "1 error"]);
    assert_eq!(ed.toast_history().len(), 3);
    assert_eq!(ed.toast_history()[0].level, ToastLevel::Success);
    assert_eq!(ed.deadline(), Some(ms(1_500)));
    ed.dismiss_toasts();
    assert!(ed.toasts().is_empty());
}

#[test]
fn theme_presets_switch_live_and_emit_notification() {
    let mut ed = Editor::new(80, 24);
    assert_eq!(ed.theme().preset_name(), "default");
    ed.theme_command(Some("tokyo-night"));
    assert_eq!(ed.theme().preset_name(), "tokyo-night");
    assert_eq!(ed.toasts().len(), 1);
    assert!(ed.toasts()[0].text.contains("tokyo-night"));
    ed.cycle_theme(true);
    assert_eq!(ed.theme().preset_name(), "catppuccin-mocha");
}
