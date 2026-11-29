//! Terminal buffers and the terminal mode (Stage 13d-2 D6, D7).

use std::time::Duration;

use super::*;
use crate::document::Timestamp;
use crate::editor::test_keys::press;
use crate::term::TermScreen;
use crate::{Context, Event, KeyCode, Text};

/// An editor showing a terminal buffer, focused, in terminal mode.
fn terminal() -> (Editor, ViewId, DocumentId, Owner) {
    let mut ed = Editor::new(80, 24);
    let owner = ed.new_owner("t").unwrap();
    let doc = ed.open_terminal(owner, "term", (80, 23)).unwrap();
    let view = ed.open_view(doc).unwrap();
    ed.terminal_enter(view);
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::TERMINAL);
    (ed, view, doc, owner)
}

/// What the terminal was sent, all together.
fn sent(ed: &mut Editor) -> Vec<u8> {
    let mut out = Vec::new();
    for r in ed.take_requests() {
        if let Request::TerminalInput { bytes, .. } = r {
            out.extend(bytes);
        }
    }
    out
}

#[test]
fn unbound_keys_go_to_the_terminal() {
    let (mut ed, _, doc, _) = terminal();
    press(&mut ed, "l s ret C-c up");
    let requests = ed.take_requests();
    assert!(
        matches!(
            &requests[..],
            [Request::TerminalInput { doc: d, bytes }] if *d == doc && bytes == b"ls\r\x03\x1b[A"
        ),
        "{requests:?}"
    );
    assert_eq!(
        ed.document(doc).unwrap().text().to_string(),
        "",
        "the buffer is untouched"
    );
}

#[test]
fn application_cursor_keys_follow_the_screen() {
    let (mut ed, _, doc, _) = terminal();
    let mut screen = TermScreen::blank(80, 23);
    screen.app_cursor = true;
    ed.set_terminal_screen(doc, screen);
    press(&mut ed, "up");
    assert_eq!(sent(&mut ed), b"\x1bOA");
}

#[test]
fn esc_esc_leaves_the_terminal_mode() {
    let (mut ed, view, _, _) = terminal();
    press(&mut ed, "esc esc");
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(sent(&mut ed), b"", "neither esc reached the program");
    // In normal mode keys act on the editor; `terminal-enter` goes back.
    press(&mut ed, "l");
    assert_eq!(sent(&mut ed), b"");
    ed.run_named("terminal-enter", &Context::default());
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::TERMINAL);
}

#[test]
fn esc_alone_is_sent_after_the_timeout() {
    let (mut ed, _, _, _) = terminal();
    let t0 = ed.now();
    ed.handle_at(&Event::Key(KeyEvent::plain(KeyCode::Esc)), t0);
    assert_eq!(sent(&mut ed), b"", "pending: it may be `esc esc`");
    let due = ed.deadline().expect("the sequence's deadline");
    ed.tick_at(due.saturating_add(Duration::from_millis(1)));
    assert_eq!(sent(&mut ed), b"\x1b", "a lone esc reaches the program");
}

#[test]
fn abandoned_prefix_keys_are_sent_in_order() {
    let (mut ed, view, _, _) = terminal();
    press(&mut ed, "esc x");
    assert_eq!(sent(&mut ed), b"\x1bx");
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::TERMINAL);
    // A timed-out prefix followed by a key: sent as the key comes.
    let t0 = ed.now();
    ed.handle_at(&Event::Key(KeyEvent::plain(KeyCode::Esc)), t0);
    let late = Timestamp::from_nanos(t0.as_nanos() + 5_000_000_000);
    ed.handle_at(&Event::Key(KeyEvent::plain(KeyCode::Char('y'))), late);
    assert_eq!(sent(&mut ed), b"\x1by");
}

#[test]
fn a_paste_is_bracketed_when_the_program_asked() {
    let (mut ed, _, doc, _) = terminal();
    ed.handle(&Event::Paste {
        text: "a\nb".into(),
    });
    assert_eq!(sent(&mut ed), b"a\rb");
    let mut screen = TermScreen::blank(80, 23);
    screen.bracketed_paste = true;
    ed.set_terminal_screen(doc, screen);
    ed.handle(&Event::Paste { text: "x".into() });
    assert_eq!(sent(&mut ed), b"\x1b[200~x\x1b[201~");
}

#[test]
fn normal_mode_does_not_edit_a_terminal() {
    let (mut ed, view, doc, _) = terminal();
    ed.set_mode(view, ModeId::NORMAL);
    press(&mut ed, "i a b esc");
    assert_eq!(ed.document(doc).unwrap().text().to_string(), "");
}

#[test]
fn only_a_terminal_takes_the_terminal_mode() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("x"), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_mode(view, ModeId::TERMINAL);
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(ed.message(), "not a terminal");
}

#[test]
fn closing_or_unloading_ends_the_program() {
    let (mut ed, _, doc, owner) = terminal();
    ed.take_requests();
    ed.remove_owner(owner);
    assert!(!ed.is_terminal(doc));
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::TerminalClose { doc: d } if *d == doc))
    );
}

#[test]
fn sizes_come_from_the_pane() {
    let (ed, _, doc, _) = terminal();
    assert_eq!(ed.terminal_sizes(), vec![(doc, 80, 23)]);
}

#[test]
fn terminals_are_capped_per_plugin_and_kill_keeps_the_buffer() {
    let (mut ed, _, doc, owner) = terminal();
    for _ in 1..MAX_TERMINALS_PER_OWNER {
        ed.open_terminal(owner, "more", (10, 2)).unwrap();
    }
    assert_eq!(
        ed.open_terminal(owner, "ninth", (10, 2)),
        Err(EditorError::Plugin("at most 8 terminals per plugin"))
    );
    // Another plugin still may.
    let other = ed.new_owner("u").unwrap();
    assert!(ed.open_terminal(other, "its", (10, 2)).is_ok());
    ed.take_requests();
    ed.terminal_kill(doc);
    assert!(matches!(
        &ed.take_requests()[..],
        [Request::TerminalClose { doc: d }] if *d == doc
    ));
    assert!(ed.is_terminal(doc), "the buffer stays a terminal");
}

#[test]
fn a_plugin_closes_only_its_own_buffers() {
    let (mut ed, _, doc, owner) = terminal();
    let other = ed.new_owner("u").unwrap();
    assert_eq!(
        ed.close_scratch(other, doc),
        Err(EditorError::Plugin("not a buffer of this plugin"))
    );
    ed.take_requests();
    ed.close_scratch(owner, doc).unwrap();
    assert!(ed.document(doc).is_none());
    // Its program goes with it.
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::TerminalClose { doc: d } if *d == doc))
    );
}
