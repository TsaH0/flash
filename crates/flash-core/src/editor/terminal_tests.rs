//! Terminal buffers and the terminal mode (Stage 13d-2 D6, D7).

use std::time::Duration;

use super::*;
use crate::document::Timestamp;
use crate::editor::picker_tests::settle;
use crate::editor::test_keys::press;
use crate::term::TermScreen;
use crate::{
    Context, DockSide, EditorEvent, Event, EventKinds, KeyCode, PaneSpec, PanelKind, PanelSpec,
    Size, Text,
};

/// An editor showing a terminal buffer, focused, in terminal mode.
fn terminal() -> (Editor, ViewId, DocumentId, Owner) {
    let mut ed = Editor::new(80, 24);
    let owner = ed.new_owner("t").unwrap();
    let doc = ed.open_terminal(owner, "term", (80, 23), false).unwrap();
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
        ed.open_terminal(owner, "more", (10, 2), false).unwrap();
    }
    assert_eq!(
        ed.open_terminal(owner, "one too many", (10, 2), false),
        Err(EditorError::Plugin("at most 16 terminals per plugin"))
    );
    // Another plugin still may.
    let other = ed.new_owner("u").unwrap();
    assert!(ed.open_terminal(other, "its", (10, 2), false).is_ok());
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

// ---- Terminal panes and tabs (DECISIONS 174) ----

#[test]
fn ctrl_backslash_leaves_the_terminal_mode() {
    // `C-\` as the kitty protocol and the GUI send it, and `C-4`: what
    // crossterm reads the legacy byte 0x1c as.
    for key in ["C-\\", "C-4"] {
        let (mut ed, view, _, _) = terminal();
        ed.take_requests();
        press(&mut ed, key);
        assert_eq!(ed.view(view).unwrap().mode(), ModeId::NORMAL, "{key}");
        assert_eq!(sent(&mut ed), b"", "{key} is not sent to the program");
    }
}

/// An editor showing file `a`, and a terminal of plugin `owner`'s not
/// shown yet (listed or not).
fn file_and_terminal(listed: bool) -> (Editor, ViewId, DocumentId, Owner) {
    let mut ed = Editor::new(80, 24);
    let file = ed.open(Text::from("a"), None);
    let view = ed.open_view(file).unwrap();
    let owner = ed.new_owner("t").unwrap();
    let doc = ed.open_terminal(owner, "term", (80, 23), listed).unwrap();
    (ed, view, doc, owner)
}

#[test]
fn a_terminal_shown_here_replaces_the_tile_and_comes_back_from_the_buffer_picker() {
    let (mut ed, file_view, term, owner) = file_and_terminal(true);
    let tv = ed.show_buffer(owner, term, ShowAt::Here).unwrap();
    assert_eq!(ed.focus(), Some(tv));
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.view(tv).unwrap().doc(), term);
    // Back to the file: the terminal is hidden, still listed.
    ed.set_focus(file_view).unwrap();
    assert_eq!(ed.tiles()[0].0, file_view);
    ed.run_named("picker-buffers", &Context::default());
    settle(&mut ed);
    let p = ed.picker().expect("the buffer picker");
    let labels: Vec<String> = (0..p.rows().len())
        .map(|i| p.item(i).unwrap().label.clone())
        .collect();
    assert!(labels.iter().any(|l| l == "term"), "{labels:?}");
    // Picking it shows the same view (the same terminal) in the tile.
    let at = labels.iter().position(|l| l == "term").unwrap();
    for _ in 0..at {
        press(&mut ed, "C-n");
        settle(&mut ed);
    }
    press(&mut ed, "ret");
    assert_eq!(ed.focus(), Some(tv));
    assert_eq!(ed.tiles()[0].0, tv);
}

#[test]
fn an_unlisted_terminal_stays_out_of_the_buffer_picker() {
    let (mut ed, file_view, term, owner) = file_and_terminal(false);
    ed.show_buffer(owner, term, ShowAt::Here).unwrap();
    ed.set_focus(file_view).unwrap();
    ed.run_named("picker-buffers", &Context::default());
    settle(&mut ed);
    let p = ed.picker().expect("the buffer picker");
    assert_eq!(p.rows().len(), 1, "only the file");
}

#[test]
fn a_listed_terminal_never_shown_is_in_the_buffer_picker() {
    let (mut ed, _, _, _) = file_and_terminal(true);
    ed.run_named("picker-buffers", &Context::default());
    settle(&mut ed);
    assert_eq!(ed.picker().expect("the buffer picker").rows().len(), 2);
}

#[test]
fn a_terminal_shown_in_a_split_sits_beside_or_below() {
    let (mut ed, file_view, term, owner) = file_and_terminal(true);
    let right = ed
        .show_buffer(owner, term, ShowAt::Split { vertical: true })
        .unwrap();
    assert_eq!(ed.focus(), Some(right));
    let tiles = ed.tiles().to_vec();
    assert_eq!(tiles.len(), 2);
    let (f, t) = (tiles[0].1, tiles[1].1);
    assert_eq!(tiles[0].0, file_view);
    assert!(t.x > f.x && t.y == f.y, "beside: {f:?} {t:?}");
    // The same terminal in a second pane, below the first: both show it.
    let below = ed
        .show_buffer(owner, term, ShowAt::Split { vertical: false })
        .unwrap();
    assert_ne!(below, right);
    let r = ed.tiles().iter().find(|(v, _)| *v == right).unwrap().1;
    let b = ed.tiles().iter().find(|(v, _)| *v == below).unwrap().1;
    assert!(b.y > r.y && b.x == r.x, "below: {r:?} {b:?}");
}

#[test]
fn auto_splits_along_the_longer_side_of_the_focused_tile() {
    // 80 × 23: wider than twice its height, so beside.
    let (mut ed, _, term, owner) = file_and_terminal(true);
    assert!(ed.split_beside_is_squarer());
    let right = ed.show_buffer(owner, term, ShowAt::Auto).unwrap();
    let r = ed.tiles().iter().find(|(v, _)| *v == right).unwrap().1;
    assert!(r.x > 0 && r.y == 0, "{r:?}");
    // About 40 × 23 now: below.
    assert!(!ed.split_beside_is_squarer());
    let other = ed.open_terminal(owner, "two", (10, 2), true).unwrap();
    let below = ed.show_buffer(owner, other, ShowAt::Auto).unwrap();
    let b = ed.tiles().iter().find(|(v, _)| *v == below).unwrap().1;
    assert!(b.y > 0 && b.x == r.x, "{b:?}");
}

#[test]
fn a_plugin_shows_only_its_own_buffers() {
    let (mut ed, file_view, term, _) = file_and_terminal(true);
    let other = ed.new_owner("u").unwrap();
    assert_eq!(
        ed.show_buffer(other, term, ShowAt::Here),
        Err(EditorError::Plugin("not a buffer of this plugin"))
    );
    let file = ed.view(file_view).unwrap().doc();
    assert_eq!(
        ed.show_buffer(other, file, ShowAt::Here),
        Err(EditorError::Plugin("not a buffer of this plugin"))
    );
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.focus(), Some(file_view));
}

#[test]
fn closing_the_only_tiles_terminal_shows_the_hidden_file_again() {
    let (mut ed, file_view, term, owner) = file_and_terminal(true);
    ed.show_buffer(owner, term, ShowAt::Here).unwrap();
    ed.close_scratch(owner, term).unwrap();
    assert_eq!(ed.focus(), Some(file_view));
    assert_eq!(ed.tiles().len(), 1);
    assert_eq!(ed.tiles()[0].0, file_view);
}

#[test]
fn a_tile_emptied_while_a_panel_is_focused_is_filled_again() {
    let (mut ed, file_view, term, owner) = file_and_terminal(true);
    let tv = ed.show_buffer(owner, term, ShowAt::Here).unwrap();
    let dock = ed
        .open_scratch(
            owner,
            ScratchSpec {
                name: "dock".into(),
                text: Text::from("d"),
                language: None,
                read_only: true,
                listed: false,
            },
        )
        .unwrap();
    let spec = PanelSpec {
        kind: PanelKind::Dock {
            side: DockSide::Bottom,
            size: Size::Percent(30),
        },
        title: "dock".into(),
        header: String::new(),
        footer: String::new(),
        panes: vec![PaneSpec {
            doc: dock,
            width: None,
            primary: true,
        }],
    };
    let panel = ed.open_panel(owner, spec, Some(0)).unwrap();
    let pane = ed.panel_views(panel)[0];
    assert_eq!(ed.focus(), Some(pane));
    // The terminal's program ended while the dock had the focus.
    ed.close_scratch(owner, term).unwrap();
    assert!(ed.view(tv).is_none());
    assert_eq!(ed.focus(), Some(pane), "the focus stays in the dock");
    assert_eq!(ed.tiles().len(), 1, "the tile shows the file again");
    assert_eq!(ed.tiles()[0].0, file_view);
}

#[test]
fn terminals_per_plugin_allow_panes_and_tabs() {
    assert_eq!(MAX_TERMINALS_PER_OWNER, 16);
}

#[test]
fn focusing_a_view_tells_view_focus_subscribers() {
    use std::cell::RefCell;
    use std::rc::Rc;
    let (mut ed, file_view, term, owner) = file_and_terminal(true);
    let log: Rc<RefCell<Vec<EditorEvent>>> = Rc::default();
    let l = Rc::clone(&log);
    // A batch comes whole: only its focus events are looked at.
    ed.subscribe(EventKinds::VIEW_FOCUS, owner, move |_, batch| {
        l.borrow_mut().extend(
            batch
                .iter()
                .filter(|e| matches!(e, EditorEvent::ViewFocused { .. }))
                .cloned(),
        );
        Effects::default()
    })
    .unwrap();
    let tv = ed.show_buffer(owner, term, ShowAt::Here).unwrap();
    ed.flush_events();
    assert_eq!(*log.borrow(), [EditorEvent::ViewFocused { view: tv }]);
    log.borrow_mut().clear();
    // Focusing the focused view again says nothing.
    ed.set_focus(tv).unwrap();
    ed.flush_events();
    assert!(log.borrow().is_empty());
    ed.set_focus(file_view).unwrap();
    ed.flush_events();
    assert_eq!(
        *log.borrow(),
        [EditorEvent::ViewFocused { view: file_view }]
    );
    // Not part of `all`.
    assert!(!EventKinds::ALL.contains(EventKinds::VIEW_FOCUS));
}

#[test]
fn next_buffer_skips_unlisted_plugin_buffers() {
    let mut ed = Editor::new(80, 24);
    let a = ed.open(Text::from("a"), None);
    let view = ed.open_view(a).unwrap();
    let owner = ed.new_owner("t").unwrap();
    // A panel's buffer, unlisted: `g n` must not show it in the tile.
    ed.open_scratch(
        owner,
        ScratchSpec {
            name: "hidden".into(),
            text: Text::from("h"),
            language: None,
            read_only: true,
            listed: false,
        },
    )
    .unwrap();
    let term = ed.open_terminal(owner, "term", (80, 23), true).unwrap();
    press(&mut ed, "g n");
    let shown = ed.view(ed.focus().unwrap()).unwrap().doc();
    assert_eq!(shown, term, "the listed terminal is next");
    press(&mut ed, "g n");
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc(), a);
    assert_eq!(ed.tiles()[0].0, view, "back to the file's own view");
}

#[test]
fn only_an_esc_sequence_in_a_terminal_has_the_short_timeout() {
    // A two-key prefix in the terminal mode (as the plugin's `A-p x`)
    // keeps the ordinary `sequence-timeout-ms` (1000): a person needs
    // longer than the lone `esc`'s 200 ms between its keys.
    let (mut ed, view, _, _) = terminal();
    ed.load_config(
        "config.toml",
        Some("[keys.terminal]\n\"A-p x\" = \"terminal-leave\"\n"),
    );
    assert_eq!(ed.config_errors(), []);
    ed.take_requests();
    let t0 = ed.now();
    ed.handle_at(&Event::Key(KeyEvent::plain(KeyCode::Esc)), t0);
    let esc_due = ed.deadline().unwrap().as_nanos() - t0.as_nanos();
    assert!(esc_due <= 200_000_001, "{esc_due}");
    ed.tick_at(Timestamp::from_nanos(t0.as_nanos() + esc_due));
    assert_eq!(sent(&mut ed), b"\x1b");
    // `A-p`, then `x` 600 ms later: still the sequence.
    let t1 = Timestamp::from_nanos(t0.as_nanos() + 1_000_000_000);
    let alt_p = crate::parse_key("A-p").unwrap();
    ed.handle_at(&Event::Key(alt_p), t1);
    let due = ed.deadline().unwrap().as_nanos() - t1.as_nanos();
    assert!(due > 900_000_000, "{due}");
    let t2 = Timestamp::from_nanos(t1.as_nanos() + 600_000_000);
    ed.tick_at(t2);
    ed.handle_at(&Event::Key(KeyEvent::plain(KeyCode::Char('x'))), t2);
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(sent(&mut ed), b"", "neither key reached the program");
}

#[test]
fn the_terminal_esc_timeout_is_an_option() {
    let (mut ed, _, _, _) = terminal();
    ed.load_config(
        "config.toml",
        Some("[options]\nterminal-esc-timeout-ms = 50\n"),
    );
    assert_eq!(ed.config_errors(), []);
    let t0 = ed.now();
    ed.handle_at(&Event::Key(KeyEvent::plain(KeyCode::Esc)), t0);
    let due = ed.deadline().unwrap().as_nanos() - t0.as_nanos();
    assert!(due <= 50_000_001, "{due}");
}

#[test]
fn closing_the_focused_pane_focuses_the_one_before_it_as_helix_does() {
    // [a | [b / c]]: closing c focuses b (its neighbour), not a.
    let (mut ed, a, term, owner) = file_and_terminal(true);
    let b = ed
        .show_buffer(owner, term, ShowAt::Split { vertical: true })
        .unwrap();
    let other = ed.open_terminal(owner, "c", (10, 2), true).unwrap();
    let c = ed
        .show_buffer(owner, other, ShowAt::Split { vertical: false })
        .unwrap();
    assert_eq!(ed.focus(), Some(c));
    ed.close_scratch(owner, other).unwrap();
    assert_eq!(ed.focus(), Some(b), "the pane before it");
    // A view closed: the same.
    ed.run_named("vsplit", &Context::default());
    let d = ed.focus().unwrap();
    assert_ne!(d, b);
    ed.close_view(d).unwrap();
    assert_eq!(ed.focus(), Some(b));
    // The first pane closed: the last one (wrapping), as Helix.
    ed.set_focus(a).unwrap();
    ed.close_view(a).unwrap();
    assert_eq!(ed.focus(), Some(b));
}
