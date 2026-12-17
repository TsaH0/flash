//! What the editor answers for plugins (input, confirm), plugin timers, and
//! the new events.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::*;

fn editor() -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("abc\n"), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

fn ms(n: u64) -> Timestamp {
    Timestamp::from_nanos(n * 1_000_000)
}

#[test]
fn input_is_answered_with_the_line_or_nothing() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.ask_plugin_input(p, 7, "name: ", "ab");
    assert_eq!(ed.prompt().unwrap().input(), "ab");
    press(&mut ed, "c ret");
    assert_eq!(
        ed.take_plugin_answers(),
        [(p, 7, IoAnswer::Input(Some("abc".into())))]
    );
    ed.ask_plugin_input(p, 8, "name: ", "");
    press(&mut ed, "x esc");
    assert_eq!(ed.take_plugin_answers(), [(p, 8, IoAnswer::Input(None))]);
    // Another prompt opening over it answers it as cancelled.
    ed.ask_plugin_input(p, 9, "name: ", "");
    ed.run_named("command-line", &Context::default());
    assert_eq!(ed.take_plugin_answers(), [(p, 9, IoAnswer::Input(None))]);
    press(&mut ed, "esc");
    // With a prompt open, a plugin's ask is answered at once.
    press(&mut ed, ":");
    ed.ask_plugin_input(p, 10, "name: ", "");
    assert_eq!(ed.take_plugin_answers(), [(p, 10, IoAnswer::Input(None))]);
    assert_eq!(ed.prompt().unwrap().kind(), &PromptKind::Command);
}

#[test]
fn confirm_answers_yes_or_no() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    for (keys, yes) in [("y", true), ("n", false), ("esc", false)] {
        ed.ask_plugin_confirm(p, 1, "Trash a?");
        assert!(ed.prompt().unwrap().kind().is_question());
        assert!(ed.prompt().unwrap().label().contains("Trash a?"));
        press(&mut ed, keys);
        assert_eq!(
            ed.take_plugin_answers(),
            [(p, 1, IoAnswer::Confirm(yes))],
            "{keys}"
        );
    }
}

#[test]
fn removing_the_owner_closes_its_prompt_and_drops_its_answers_and_timers() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    ed.ask_plugin_input(p, 1, "x: ", "");
    ed.add_plugin_timer(p, Duration::from_millis(5), false)
        .unwrap();
    ed.remove_owner(p);
    assert!(ed.prompt().is_none());
    assert!(ed.take_plugin_answers().is_empty(), "nothing to answer");
    assert_eq!(ed.deadline(), None);
}

#[test]
fn timers_fire_through_the_deadline() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    let once = ed
        .add_plugin_timer(p, Duration::from_millis(100), false)
        .unwrap();
    assert_eq!(ed.deadline(), Some(ms(100)));
    ed.tick_at(ms(99));
    assert!(ed.take_fired_timers().is_empty());
    ed.tick_at(ms(100));
    assert_eq!(ed.take_fired_timers(), [(p, once)]);
    assert_eq!(ed.deadline(), None, "fired once");
    let every = ed
        .add_plugin_timer(p, Duration::from_millis(50), true)
        .unwrap();
    let mut fired = 0;
    for t in [150, 200, 250] {
        ed.tick_at(ms(t));
        fired += ed.take_fired_timers().len();
    }
    assert_eq!(fired, 3);
    // Far behind: one firing, then on its period from now.
    ed.tick_at(ms(1000));
    assert_eq!(ed.take_fired_timers(), [(p, every)]);
    assert_eq!(ed.deadline(), Some(ms(1050)));
    assert!(ed.cancel_plugin_timer(p, every));
    assert!(!ed.cancel_plugin_timer(p, every), "gone");
    assert_eq!(ed.deadline(), None);
    // Another owner cannot cancel it.
    let t = ed
        .add_plugin_timer(p, Duration::from_millis(1), false)
        .unwrap();
    let q = ed.new_owner("q").unwrap();
    assert!(!ed.cancel_plugin_timer(q, t));
}

#[test]
fn an_owner_has_at_most_max_timers() {
    let (mut ed, _) = editor();
    let p = ed.new_owner("p").unwrap();
    for _ in 0..MAX_PLUGIN_TIMERS {
        ed.add_plugin_timer(p, Duration::from_secs(1), false)
            .unwrap();
    }
    assert!(
        ed.add_plugin_timer(p, Duration::from_secs(1), false)
            .is_err()
    );
}

fn collect(ed: &mut Editor, kinds: EventKinds) -> Arc<Mutex<Vec<EditorEvent>>> {
    // The setup's own events are not the test's.
    ed.flush_events();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s = Arc::clone(&seen);
    let o = ed.new_owner("watch").unwrap();
    ed.subscribe(kinds, o, move |_, events| {
        s.lock().unwrap().extend_from_slice(events);
        Effects::default()
    })
    .unwrap();
    seen
}

#[test]
fn buffers_focus_and_resizes_are_events() {
    let (mut ed, _) = editor();
    let seen = collect(
        &mut ed,
        EventKinds::BUFFER | EventKinds::FOCUS | EventKinds::RESIZE,
    );
    let doc = ed.open(Text::from("x"), None);
    ed.close_document(doc).unwrap();
    ed.handle(&Event::Focus { gained: false });
    ed.handle(&Event::Focus { gained: true });
    ed.handle(&Event::Resize {
        width: 50,
        height: 10,
    });
    ed.flush_events();
    assert_eq!(
        *seen.lock().unwrap(),
        [
            EditorEvent::BufferOpened { doc },
            EditorEvent::BufferClosed { doc },
            EditorEvent::FocusLost,
            EditorEvent::FocusGained,
            EditorEvent::Resized {
                width: 50,
                height: 10
            },
        ]
    );
}

#[test]
fn a_save_is_an_event() {
    let (mut ed, view) = editor();
    let doc = ed.view(view).unwrap().doc();
    let seen = collect(&mut ed, EventKinds::SAVE);
    let path = std::path::PathBuf::from("/nonexistent/a.txt");
    let saved = crate::file::Saved {
        target: path.clone(),
        method: crate::file::SaveMethod::Atomic,
        disk: crate::file::DiskState {
            size: 1,
            modified: None,
            hash: 0,
        },
        dir_synced: true,
    };
    // Delivered when the save's answer comes, with no key after it
    // (`cp-run` saved, then judged only at the next key).
    ed.saved(doc, path, Ok(saved));
    assert_eq!(*seen.lock().unwrap(), [EditorEvent::Saved { doc }]);
}

// ---- visible ----

#[test]
fn visible_is_sent_when_the_lines_on_screen_or_the_text_change() {
    let mut ed = Editor::new(40, 6);
    let text: String = (0..100).map(|i| format!("line {i}\n")).collect();
    let doc = ed.open(Text::from(text.as_str()), None);
    let view = ed.open_view(doc).unwrap();
    ed.flush_events();
    let seen = collect(&mut ed, EventKinds::VISIBLE);
    let take = |seen: &Arc<Mutex<Vec<EditorEvent>>>| std::mem::take(&mut *seen.lock().unwrap());
    // The first flush after subscribing says what is shown.
    ed.flush_events();
    assert_eq!(
        take(&seen),
        [EditorEvent::Visible {
            view,
            first: 0,
            last: 4
        }]
    );
    // A move inside the screen: nothing.
    press(&mut ed, "j");
    assert_eq!(take(&seen), []);
    // A scroll: once.
    press(&mut ed, "g e");
    let got = take(&seen);
    assert_eq!(got.len(), 1, "{got:?}");
    assert!(matches!(got[0], EditorEvent::Visible { first, .. } if first > 90));
    // An edit: once.
    press(&mut ed, "i x esc");
    assert_eq!(take(&seen).len(), 1);
}

#[test]
fn owner_filtered_takes_leave_other_owners_work_in_order() {
    // Two plugin hosts (WASM, then Luau) share one queue: each takes only
    // its own owners' answers and timers, and never drops another's.
    let (mut ed, _) = editor();
    let wasm = ed.new_owner("wasm").unwrap();
    let luau = ed.new_owner("luau").unwrap();
    ed.ask_plugin_input(luau, 1, "a: ", "");
    press(&mut ed, "esc");
    ed.ask_plugin_input(wasm, 2, "b: ", "");
    press(&mut ed, "esc");
    ed.ask_plugin_input(luau, 3, "c: ", "");
    press(&mut ed, "esc");
    assert_eq!(
        ed.take_plugin_answers_where(|o| o == wasm),
        [(wasm, 2, IoAnswer::Input(None))]
    );
    assert!(ed.has_plugin_work(), "the other owner's answers wait");
    assert_eq!(
        ed.take_plugin_answers(),
        [
            (luau, 1, IoAnswer::Input(None)),
            (luau, 3, IoAnswer::Input(None))
        ]
    );

    let tw = ed
        .add_plugin_timer(wasm, Duration::from_millis(10), false)
        .unwrap();
    let tl = ed
        .add_plugin_timer(luau, Duration::from_millis(10), false)
        .unwrap();
    ed.tick_at(ms(10));
    assert_eq!(ed.take_fired_timers_where(|o| o == wasm), [(wasm, tw)]);
    assert_eq!(ed.take_fired_timers_where(|o| o == wasm), []);
    assert_eq!(ed.take_fired_timers(), [(luau, tl)]);
    assert!(!ed.has_plugin_work());
}

/// Regression: a file that finished loading told the hooks at the next key,
/// so a plugin that opened it could not act on it.
#[test]
fn an_opened_file_is_delivered_when_it_loads() {
    let (mut ed, _) = editor();
    let seen = collect(&mut ed, EventKinds::VIEW);
    ed.opened("/p/new.txt".into(), Err(crate::file::LoadError::NotFound));
    let seen = seen.lock().unwrap();
    assert!(
        seen.iter()
            .any(|e| matches!(e, EditorEvent::ViewOpened { .. })),
        "{seen:?}"
    );
}
