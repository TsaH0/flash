//! Hand-written cases for the headless editor: keys, lifecycle, scrolling,
//! and effects.

use super::*;
use crate::{
    ChangeSet, CommitError, NodeId, Range, Revision, Selection, Text, Timestamp, Transaction,
};

fn key(code: KeyCode, modifiers: Modifiers) -> Event {
    Event::Key(KeyEvent::new(code, modifiers))
}

fn plain(code: KeyCode) -> Event {
    Event::Key(KeyEvent::plain(code))
}

fn ctrl(code: KeyCode) -> Event {
    key(code, Modifiers::CTRL)
}

fn alt(code: KeyCode) -> Event {
    key(code, Modifiers::ALT)
}

/// The Stage 6 keys these tests were written with (`A-z` undo, `A-y`
/// redo, `A-down` add a cursor, `C-q` quit, `C-o` open, `C-v` paste,
/// `C-home`/`C-end` in normal mode, `C-pageup`/`C-pagedown` views), which
/// Stage 11b-1 removed from the
/// defaults (manifest class R; DECISIONS 078). A test config binds them, so
/// the tests keep driving the same commands through the same key path.
pub(crate) const LEGACY_KEYS: &str = r#"
[keys.insert]
"A-z" = "undo"
"A-y" = "redo"
"A-Z" = "redo"
"A-up" = "add-cursor-above"
"A-down" = "add-cursor-below"
"C-q" = "quit"
"C-o" = "open"
"C-v" = "paste"
"C-pageup" = "previous-view"
"C-pagedown" = "next-view"
[keys.normal]
"A-z" = "undo"
"A-y" = "redo"
"C-q" = "quit"
"C-o" = "open"
"C-home" = "move-document-start"
"C-end" = "move-document-end"
"C-pageup" = "previous-view"
"C-pagedown" = "next-view"
"#;

/// Binds [`LEGACY_KEYS`] in `ed`'s user layer.
pub(crate) fn legacy_keys(ed: &mut Editor) {
    ed.load_config("legacy keys (test)", Some(LEGACY_KEYS));
    assert_eq!(ed.config_errors(), [], "legacy keys");
    // Not the tests' subject: the load's own message.
    ed.message.clear();
}

/// An 80×24 editor with one document showing `s` in one focused view.
fn editor(s: &str) -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    legacy_keys(&mut ed);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    insert_mode(&mut ed, view);
    (ed, doc, view)
}

/// Puts `view` in insert mode with a cursor at the start of each
/// selection, like `i` (the Stage 6 keys live on in insert mode).
pub(crate) fn insert_mode(ed: &mut Editor, view: ViewId) {
    ed.set_mode(view, ModeId::INSERT);
    let sel = ed.selection(view).unwrap().clone();
    let points = sel.ranges().iter().map(|r| crate::Range::point(r.start()));
    let points = crate::Selection::new(points, sel.primary_index()).unwrap();
    ed.set_selection(view, points).unwrap();
    ed.flush_events();
}

fn text(ed: &Editor, doc: DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

fn heads(ed: &Editor, view: ViewId) -> Vec<usize> {
    ed.selection(view)
        .unwrap()
        .ranges()
        .iter()
        .map(Range::head)
        .collect()
}

#[test]
fn typing_moving_and_deleting() {
    let (mut ed, doc, view) = editor("ab\ncd");
    for e in [
        plain(KeyCode::Char('x')),
        plain(KeyCode::Right),
        plain(KeyCode::Down),
        plain(KeyCode::Backspace),
    ] {
        ed.handle(&e);
    }
    assert_eq!(text(&ed, doc), "xab\nc");
    assert_eq!(heads(&ed, view), [5]);
}

#[test]
fn shift_extends() {
    let (mut ed, doc, view) = editor("abc");
    ed.handle(&key(KeyCode::Right, Modifiers::SHIFT));
    ed.handle(&key(KeyCode::Right, Modifiers::SHIFT));
    assert_eq!(
        ed.selection(view),
        Some(&Selection::single(Range::new(0, 2)))
    );
    // Insert mode's Backspace deletes before the head, as Helix does
    // (DECISIONS 121); the range keeps the rest of its text.
    ed.handle(&plain(KeyCode::Backspace));
    assert_eq!(text(&ed, doc), "ac");
    assert_eq!(
        ed.selection(view),
        Some(&Selection::single(Range::new(0, 1)))
    );
}

#[test]
fn alt_down_adds_cursor_and_typing_hits_both() {
    let (mut ed, doc, view) = editor("ab\ncd");
    ed.handle(&key(KeyCode::Down, Modifiers::ALT));
    assert_eq!(heads(&ed, view), [0, 3]);
    assert_eq!(ed.selection(view).unwrap().primary_index(), 1);
    ed.handle(&plain(KeyCode::Char('y')));
    assert_eq!(text(&ed, doc), "yab\nycd");
    // Stage 6's Esc (keep the primary) is the `keep-primary` command; Esc
    // in insert mode now returns to normal mode.
    ed.run_named("keep-primary", &Context::default());
    assert_eq!(ed.selection(view), Some(&Selection::point(5)));
}

#[test]
fn paste_is_one_insert() {
    let (mut ed, doc, _) = editor("ab\ncd");
    ed.handle(&key(KeyCode::Down, Modifiers::ALT));
    ed.handle(&Event::Paste {
        text: "p\nq".to_owned(),
    });
    assert_eq!(text(&ed, doc), "p\nqab\np\nqcd");
    assert_eq!(ed.document(doc).unwrap().revision().get(), 1);
}

#[test]
fn ctrl_q_quits() {
    let (mut ed, doc, _) = editor("");
    assert!(!ed.should_quit());
    let fx = ed.handle(&ctrl(KeyCode::Char('q')));
    assert!(fx.quit);
    assert!(ed.should_quit());
    assert_eq!(text(&ed, doc), "");
}

#[test]
fn backspace_at_start_is_harmless() {
    let (mut ed, doc, _) = editor("ab");
    ed.handle(&plain(KeyCode::Backspace));
    assert_eq!(text(&ed, doc), "ab");
    assert_eq!(ed.message(), "");
}

#[test]
fn word_and_document_keys() {
    let (mut ed, _, view) = editor("foo bar\nbaz");
    ed.handle(&ctrl(KeyCode::Right));
    assert_eq!(heads(&ed, view), [4]);
    ed.handle(&ctrl(KeyCode::End));
    assert_eq!(heads(&ed, view), [11]);
    ed.handle(&plain(KeyCode::Home));
    assert_eq!(heads(&ed, view), [8]);
    ed.handle(&ctrl(KeyCode::Home));
    assert_eq!(heads(&ed, view), [0]);
}

#[test]
fn enter_uses_document_line_ending() {
    let (mut ed, doc, view) = editor("a\r\nb");
    ed.handle(&plain(KeyCode::Enter));
    assert_eq!(text(&ed, doc), "\r\na\r\nb");
    assert_eq!(heads(&ed, view), [2]);
    let (mut ed, doc, _) = editor("a\nb");
    ed.handle(&plain(KeyCode::Enter));
    assert_eq!(text(&ed, doc), "\na\nb");
}

#[test]
fn set_selection_validates() {
    let (mut ed, _, view) = editor("é");
    assert!(ed.set_selection(view, Selection::point(1)).is_err());
    assert!(ed.set_selection(view, Selection::point(2)).is_ok());
    assert_eq!(heads(&ed, view), [2]);
}

#[test]
fn stale_ids_rejected_after_reuse() {
    let (mut ed, doc, view) = editor("abc");
    ed.close_view(view).unwrap();
    let reused = ed.open_view(doc).unwrap();
    assert_ne!(view, reused);
    assert!(ed.view(view).is_none());
    assert!(ed.selection(view).is_none());
    assert_eq!(ed.close_view(view), Err(EditorError::NoSuchView(view)));
    assert_eq!(ed.set_focus(view), Err(EditorError::NoSuchView(view)));
    assert_eq!(
        ed.set_selection(view, Selection::point(0)),
        Err(EditorError::NoSuchView(view))
    );
    let txn = Transaction::new(ChangeSet::identity(3), None);
    assert_eq!(ed.commit(view, txn), Err(EditorError::NoSuchView(view)));
    assert_eq!(ed.document(doc).unwrap().views().count(), 1);

    ed.close_document(doc).unwrap();
    let doc2 = ed.open(Text::from("x"), None);
    assert_ne!(doc, doc2);
    assert!(ed.document(doc).is_none());
    assert_eq!(ed.open_view(doc), Err(EditorError::NoSuchDocument(doc)));
    assert_eq!(
        ed.close_document(doc),
        Err(EditorError::NoSuchDocument(doc))
    );
}

#[test]
fn close_focused_view_moves_focus() {
    let (mut ed, doc, first) = editor("abc");
    let second = ed.open_view(doc).unwrap();
    assert_eq!(ed.focus(), Some(second));
    ed.close_view(second).unwrap();
    assert_eq!(ed.focus(), Some(first));
    ed.close_view(first).unwrap();
    assert_eq!(ed.focus(), None);
    // The document stays open with no views.
    assert_eq!(ed.document(doc).unwrap().views().count(), 0);
}

#[test]
fn close_document_closes_its_views() {
    let (mut ed, doc, v1) = editor("abc");
    let v2 = ed.open_view(doc).unwrap();
    let other = ed.open(Text::from("xyz"), None);
    let v3 = ed.open_view(other).unwrap();
    ed.set_focus(v1).unwrap();
    ed.close_document(doc).unwrap();
    assert!(ed.view(v1).is_none() && ed.view(v2).is_none());
    assert_eq!(ed.focus(), Some(v3));
    assert_eq!(text(&ed, other), "xyz");
    assert_eq!(
        ed.document(other).unwrap().views().collect::<Vec<_>>(),
        [v3]
    );
}

#[test]
fn handle_without_focus_is_noop() {
    let (mut ed, doc, view) = editor("abc");
    ed.close_view(view).unwrap();
    assert_eq!(ed.handle(&plain(KeyCode::Char('x'))), Effects::default());
    assert_eq!(text(&ed, doc), "abc");
    // Quit and resize still work without a view.
    assert!(ed.handle(&ctrl(KeyCode::Char('q'))).quit);
    assert!(
        ed.handle(&Event::Resize {
            width: 10,
            height: 5
        })
        .resize
    );
    assert_eq!(ed.screen(), (10, 5));
}

#[test]
fn commit_from_background_view_maps_focused() {
    let (mut ed, doc, background) = editor("abc");
    let focused = ed.open_view(doc).unwrap();
    insert_mode(&mut ed, focused);
    ed.set_selection(focused, Selection::point(2)).unwrap();
    let txn = Transaction::insert(
        ed.document(doc).unwrap().text(),
        ed.selection(background).unwrap(),
        "xy",
    )
    .unwrap();
    assert_eq!(ed.commit(background, txn).unwrap().get(), 1);
    assert_eq!(ed.focus(), Some(focused));
    assert_eq!(heads(&ed, focused), [4]);
    ed.handle(&plain(KeyCode::Char('z')));
    assert_eq!(text(&ed, doc), "xyabzc");
    assert_eq!(heads(&ed, background), [2]);
}

#[test]
fn scroll_follows_primary_head() {
    let s: String = (0..40).map(|i| format!("line{i}\n")).collect();
    let mut ed = Editor::new(80, 11);
    legacy_keys(&mut ed);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    assert_eq!(ed.view(view).unwrap().size(), (80, 10));
    for _ in 0..15 {
        ed.handle(&plain(KeyCode::Down));
    }
    assert_eq!(ed.view(view).unwrap().top(), 6);
    let fx = ed.handle(&ctrl(KeyCode::Home));
    assert!(fx.scroll);
    assert_eq!(ed.view(view).unwrap().top(), 0);
    ed.handle(&ctrl(KeyCode::End));
    assert_eq!(ed.view(view).unwrap().top(), 31);
}

/// `scrolloff` keeps lines of context above and below the cursor, with
/// and without soft wrap (the zip review: it only applied unwrapped).
#[test]
fn scrolloff_keeps_context_lines_wrapped_or_not() {
    for wrap in [false, true] {
        let s: String = (0..40).map(|i| format!("line{i}\n")).collect();
        let mut ed = Editor::new(80, 11);
        legacy_keys(&mut ed);
        ed.set_option(Scope::Global, OptionId::SOFT_WRAP, OptionValue::Bool(wrap))
            .unwrap();
        ed.set_option(Scope::Global, OptionId::SCROLLOFF, OptionValue::Int(3))
            .unwrap();
        let doc = ed.open(Text::from(s), None);
        let view = ed.open_view(doc).unwrap();
        // 10 rows: line 6 is the last that keeps 3 below it on screen.
        for _ in 0..6 {
            ed.handle(&plain(KeyCode::Down));
        }
        assert_eq!(ed.view(view).unwrap().top(), 0, "wrap {wrap}");
        ed.handle(&plain(KeyCode::Down));
        assert_eq!(ed.view(view).unwrap().top(), 1, "wrap {wrap}");
        // Back up: line 4 is the first that needs 3 above it.
        for _ in 0..3 {
            ed.handle(&plain(KeyCode::Up));
        }
        assert_eq!(ed.view(view).unwrap().top(), 1, "wrap {wrap}");
        ed.handle(&plain(KeyCode::Up));
        assert_eq!(ed.view(view).unwrap().top(), 0, "wrap {wrap}");
        // The end of the document is not scrolled past.
        ed.handle(&ctrl(KeyCode::End));
        assert_eq!(ed.view(view).unwrap().top(), 31, "wrap {wrap}");
    }
}

/// Owner audit: on a long wrapped line, opening it and pressing `j` laid
/// the whole line out (scrolling and the row motion each counted its
/// rows). Both lay out only the rows near the screen.
#[test]
fn a_long_wrapped_line_is_laid_out_only_near_the_screen() {
    let walked = || crate::layout::WALKED.with(|w| w.get());
    let start = walked();
    let mut ed = Editor::new(80, 11);
    ed.set_option(Scope::Global, OptionId::SOFT_WRAP, OptionValue::Bool(true))
        .unwrap();
    let long = "abcdefghij".repeat(20_000);
    let doc = ed.open(Text::from(format!("{long}\nend").as_str()), None);
    let view = ed.open_view(doc).unwrap();
    for _ in 0..3 {
        ed.handle(&plain(KeyCode::Char('j')));
    }
    let n = walked() - start;
    // A few screens' worth (10 rows of 80), not the line's 200 000.
    assert!(n < 4 * 10 * 80, "walked {n} graphemes");
    let (v, _) = ed.view_document(view).unwrap();
    assert_eq!((v.top(), v.top_row()), (0, 0));
    // On the fourth row's first grapheme (a one-grapheme selection's head
    // is after it).
    let width = v.layout().config().wrap.unwrap().get();
    assert_eq!(heads(&ed, view), [3 * width + 1]);
}

#[test]
fn resize_sets_view_size() {
    let (mut ed, doc, view) = editor("abc");
    let other = ed.open_view(doc).unwrap();
    let fx = ed.handle(&Event::Resize {
        width: 100,
        height: 30,
    });
    assert!(fx.resize && fx.needs_redraw());
    assert_eq!(ed.screen(), (100, 30));
    assert_eq!(ed.view(other).unwrap().size(), (100, 29));
    assert_eq!(ed.view(view).unwrap().size(), (100, 29));
    ed.handle(&Event::Resize {
        width: 0,
        height: 0,
    });
    assert_eq!(ed.view(other).unwrap().size(), (0, 0));
    ed.handle(&plain(KeyCode::Down));
}

#[test]
fn effects_report_changes() {
    let (mut ed, _, _) = editor("ab");
    let typed = ed.handle(&plain(KeyCode::Char('x')));
    assert!(typed.text && typed.selection && !typed.scroll && !typed.quit);
    let moved = ed.handle(&plain(KeyCode::Right));
    assert!(!moved.text && moved.selection);
    let nothing = ed.handle(&plain(KeyCode::F(5)));
    assert_eq!(nothing, Effects::default());
    assert!(!nothing.needs_redraw());
    // Right at the end of the text: nothing moves.
    ed.handle(&ctrl(KeyCode::End));
    assert_eq!(ed.handle(&plain(KeyCode::Right)), Effects::default());
}

#[test]
fn failed_command_sets_message() {
    let (mut ed, doc, view) = editor("ab");
    // A hand-made transaction from outside the key map that does not fit.
    let txn = Transaction::new(ChangeSet::identity(9), None);
    assert!(matches!(ed.commit(view, txn), Err(EditorError::Commit(_))));
    assert_eq!(text(&ed, doc), "ab");
    // Commits through the API report errors as values, not messages.
    assert_eq!(ed.message(), "");
}

#[test]
fn modifiers_and_key_constructors() {
    assert_eq!(Modifiers::default(), Modifiers::NONE);
    assert_eq!(
        Modifiers::SHIFT,
        Modifiers {
            shift: true,
            ctrl: false,
            alt: false
        }
    );
    assert_eq!(
        KeyEvent::plain(KeyCode::Esc),
        KeyEvent::new(KeyCode::Esc, Modifiers::NONE)
    );
}

// ---- history (Stage 5) ----

fn at(ms: u64) -> Timestamp {
    Timestamp::from_nanos(ms * 1_000_000)
}

/// Types `s` into the focused view, one key every 10 ms from `start_ms`.
fn type_at(ed: &mut Editor, s: &str, start_ms: u64) {
    for (i, c) in s.chars().enumerate() {
        ed.handle_at(&plain(KeyCode::Char(c)), at(start_ms + 10 * i as u64));
    }
}

#[test]
fn undo_and_redo_keys() {
    let (mut ed, doc, view) = editor("");
    type_at(&mut ed, "ab", 0);
    let fx = ed.handle(&alt(KeyCode::Char('z')));
    assert!(fx.text && fx.selection, "{fx:?}");
    assert_eq!(text(&ed, doc), "");
    assert_eq!(heads(&ed, view), [0]);
    let fx = ed.handle(&alt(KeyCode::Char('y')));
    assert!(fx.text && fx.selection, "{fx:?}");
    assert_eq!(text(&ed, doc), "ab");
    assert_eq!(heads(&ed, view), [2]);
    ed.handle(&alt(KeyCode::Char('z')));
    let alt_shift = Modifiers {
        ctrl: false,
        shift: true,
        alt: true,
    };
    for code in [KeyCode::Char('z'), KeyCode::Char('Z')] {
        ed.handle(&key(code, alt_shift));
        assert_eq!(text(&ed, doc), "ab", "{code:?}");
        ed.handle(&alt(KeyCode::Char('z')));
    }
    assert_eq!(text(&ed, doc), "");
}

#[test]
fn undo_at_the_ends_reports() {
    let (mut ed, doc, _) = editor("abc");
    let fx = ed.handle(&alt(KeyCode::Char('z')));
    assert!(!fx.text && !fx.selection && fx.message, "{fx:?}");
    assert_eq!(ed.message(), "already at the oldest change");
    let fx = ed.handle(&alt(KeyCode::Char('y')));
    assert!(!fx.text && fx.message, "{fx:?}");
    assert_eq!(ed.message(), "already at the newest change");
    ed.handle(&plain(KeyCode::Char('x')));
    assert_eq!(ed.message(), "");
    assert_eq!(text(&ed, doc), "xabc");
}

#[test]
fn a_typed_word_is_one_undo_step() {
    let (mut ed, doc, _) = editor("");
    type_at(&mut ed, "héllo wörld", 0);
    ed.handle(&alt(KeyCode::Char('z')));
    assert_eq!(text(&ed, doc), "");
}

#[test]
fn every_motion_key_ends_the_group_even_without_moving() {
    for boundary in [
        plain(KeyCode::Right), // at the end: does not move
        plain(KeyCode::End),
        plain(KeyCode::Esc),
        ctrl(KeyCode::End),
        key(KeyCode::Down, Modifiers::ALT), // one line: no cursor added
    ] {
        let (mut ed, doc, _) = editor("");
        type_at(&mut ed, "ab", 0);
        ed.handle_at(&boundary, at(30));
        type_at(&mut ed, "cd", 40);
        ed.handle(&alt(KeyCode::Char('z')));
        assert_eq!(text(&ed, doc), "ab", "{boundary:?}");
    }
}

#[test]
fn a_pause_ends_the_group() {
    let (mut ed, doc, _) = editor("");
    type_at(&mut ed, "ab", 0);
    type_at(&mut ed, "cd", 5_000);
    ed.handle(&alt(KeyCode::Char('z')));
    assert_eq!(text(&ed, doc), "ab");
}

#[test]
fn handle_without_a_time_keeps_the_last_one() {
    let (mut ed, doc, _) = editor("");
    ed.handle_at(&plain(KeyCode::Char('a')), at(5_000));
    assert_eq!(ed.now(), at(5_000));
    ed.handle(&plain(KeyCode::Char('b')));
    assert_eq!(ed.now(), at(5_000));
    ed.handle(&alt(KeyCode::Char('z')));
    assert_eq!(text(&ed, doc), "");
}

#[test]
fn a_paste_is_its_own_undo_step() {
    let (mut ed, doc, _) = editor("");
    type_at(&mut ed, "a", 0);
    ed.handle_at(
        &Event::Paste {
            text: "XY".to_owned(),
        },
        at(10),
    );
    type_at(&mut ed, "b", 20);
    for expected in ["aXY", "a", ""] {
        ed.handle(&alt(KeyCode::Char('z')));
        assert_eq!(text(&ed, doc), expected);
    }
}

#[test]
fn editing_keys_group_together() {
    let (mut ed, doc, _) = editor("");
    type_at(&mut ed, "ab", 0);
    for (i, code) in [
        KeyCode::Enter,
        KeyCode::Tab,
        KeyCode::Backspace,
        KeyCode::Backspace,
        KeyCode::Delete,
    ]
    .into_iter()
    .enumerate()
    {
        ed.handle_at(&plain(code), at(30 + i as u64));
    }
    assert_eq!(text(&ed, doc), "ab");
    let node = ed.document(doc).unwrap().history().len();
    assert_eq!(node, 2, "one node");
}

#[test]
fn history_api_on_the_editor() {
    let (mut ed, doc, view) = editor("");
    let r1 = ed
        .commit(
            view,
            Transaction::new(ChangeSet::from_edits(0, [(0..0, "a")]).unwrap(), None),
        )
        .unwrap();
    ed.checkpoint(view).unwrap();
    let txn = Transaction::insert(
        ed.document(doc).unwrap().text(),
        ed.selection(view).unwrap(),
        "b",
    )
    .unwrap();
    ed.commit(view, txn).unwrap();
    assert_eq!(
        ed.document(doc).unwrap().history().len(),
        3,
        "commits are separate steps"
    );
    assert_eq!(ed.undo(view), Ok(Some(Revision(3))));
    assert_eq!(text(&ed, doc), "a");
    assert_eq!(ed.redo(view), Ok(Some(Revision(4))));
    assert_eq!(ed.goto(view, NodeId::ROOT), Ok(Some(Revision(5))));
    assert_eq!(text(&ed, doc), "");
    assert_eq!(ed.goto(view, NodeId::ROOT), Ok(None));
    assert!(r1 < Revision(5));
    assert_eq!(
        ed.goto(view, NodeId(9)),
        Err(EditorError::Commit(CommitError::NoSuchNode(NodeId(9))))
    );
    ed.close_view(view).unwrap();
    for result in [ed.undo(view), ed.redo(view), ed.goto(view, NodeId::ROOT)] {
        assert_eq!(result, Err(EditorError::NoSuchView(view)));
    }
    assert_eq!(ed.checkpoint(view), Err(EditorError::NoSuchView(view)));
}

#[test]
fn undo_scrolls_the_focused_view_to_the_restored_cursor() {
    let (mut ed, doc, view) = editor(&"line\n".repeat(100));
    ed.handle(&Event::Resize {
        width: 20,
        height: 6,
    });
    ed.handle(&plain(KeyCode::Char('x')));
    ed.handle(&ctrl(KeyCode::End));
    assert!(ed.view(view).unwrap().top() > 0);
    ed.handle(&alt(KeyCode::Char('z')));
    assert_eq!(heads(&ed, view), [0]);
    assert_eq!(ed.view(view).unwrap().top(), 0);
    assert_eq!(text(&ed, doc), "line\n".repeat(100));
}

#[test]
fn undo_from_another_view_maps_the_typing_view() {
    let (mut ed, doc, a) = editor("hello");
    let b = ed.open_view(doc).unwrap();
    ed.set_focus(a).unwrap();
    ed.set_selection(a, Selection::point(5)).unwrap();
    type_at(&mut ed, " world", 0);
    ed.set_focus(b).unwrap();
    ed.handle(&alt(KeyCode::Char('z')));
    assert_eq!(text(&ed, doc), "hello");
    // b gets the stored selection; a is mapped back to the end.
    assert_eq!(heads(&ed, b), [5]);
    assert_eq!(heads(&ed, a), [5]);
}

/// PLAN 4 `one-line`: after one jump into a long line, editing and moving
/// near the head walk only near it (the layout's marks; Stage 6 walked
/// the whole line from its start on every key).
#[test]
fn local_edits_on_a_long_line_do_not_walk_it() {
    use crate::layout::{Layout, SPACING, WALKED};
    let line: String = "ab\tc老虎é😀 ".repeat(10_000);
    let (mut ed, doc, view) = editor(&line);
    let middle = line.len() / 2;
    let middle = (middle..).find(|&o| line.is_char_boundary(o)).unwrap();
    ed.set_selection(view, Selection::point(middle)).unwrap();
    let walked = || WALKED.with(|w| w.get());
    let before = walked();
    let mut now = 0;
    // Each key walks from the nearest mark (at most SPACING bytes back)
    // plus the marks it adds up to the view's left column.
    let mut press = |ed: &mut Editor, event: Event| {
        now += 2_000_000_000;
        let start = walked();
        ed.handle_at(&event, Timestamp::from_nanos(now));
        let n = walked() - start;
        assert!(n <= 4 * SPACING + 160, "walked {n} graphemes for {event:?}");
    };
    for c in "hello\tworld".chars() {
        press(&mut ed, plain(KeyCode::Char(c)));
    }
    for code in [
        KeyCode::Backspace,
        KeyCode::Left,
        KeyCode::Left,
        KeyCode::Right,
        KeyCode::Delete,
        KeyCode::Backspace,
    ] {
        press(&mut ed, plain(code));
    }
    press(&mut ed, ctrl(KeyCode::Left));
    press(&mut ed, ctrl(KeyCode::Right));
    for _ in 0..5 {
        press(&mut ed, alt(KeyCode::Char('z')));
    }
    for _ in 0..3 {
        press(&mut ed, alt(KeyCode::Char('y')));
    }
    let local = walked() - before;
    assert!(
        local < line.len() / 4,
        "walked {local} graphemes for local keys"
    );
    // And the location is right: the same as laying the line out afresh.
    let (v, d) = ed.view_document(view).unwrap();
    assert_eq!(v.layout().revision(), d.revision());
    let c = *v.cursor().unwrap();
    let fresh = Layout::new(v.layout().config()).locate(d.text(), c.offset);
    assert_eq!(Some(c), fresh);
    assert!(text(&ed, doc).len() > line.len());
}

/// A supplementary-plane character is inserted, not taken for a special
/// key (review finding, Stage 7).
#[test]
fn supplementary_characters_insert_themselves() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(""), None);
    let view = ed.open_view(doc).unwrap();
    for c in ['i', '\u{10_0000}', '\u{10_000c}', '\u{10_ffff}'] {
        ed.handle(&Event::Key(KeyEvent::new(
            KeyCode::Char(c),
            Modifiers::NONE,
        )));
    }
    let (_, d) = ed.view_document(view).unwrap();
    assert_eq!(d.text().to_string(), "\u{10_0000}\u{10_000c}\u{10_ffff}");
}

fn with_keys(config: &str, s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let errors = ed.apply_config(super::owner::Owner::CONFIG, "test", config);
    assert!(errors.is_empty(), "{errors:?}");
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn type_keys(ed: &mut Editor, keys: &str) {
    for c in keys.chars() {
        ed.handle(&Event::Key(KeyEvent::new(
            KeyCode::Char(c),
            Modifiers::NONE,
        )));
    }
}

/// A prefix that is also bound (`g`, with `g g`) runs when the next key
/// does not continue it; if its action changes the mode, the next key is
/// resolved in the new mode (review finding, Stage 7).
#[test]
fn a_key_after_a_mode_changing_prefix_uses_the_new_mode() {
    let (mut ed, v) = with_keys("[keys.normal]\ng = \"insert-mode\"\n", "abc");
    type_keys(&mut ed, "gx");
    let (_, d) = ed.view_document(v).unwrap();
    assert_eq!(d.text().to_string(), "xabc");
}

/// The same when the prefix opens a prompt: the key goes to it.
#[test]
fn a_key_after_a_prompt_opening_prefix_goes_to_the_prompt() {
    let (mut ed, v) = with_keys("[keys.normal]\ng = \"command-line\"\n", "abc");
    type_keys(&mut ed, "gx");
    assert_eq!(ed.prompt().map(|p| p.input()), Some("x"));
    let (_, d) = ed.view_document(v).unwrap();
    assert_eq!(d.text().to_string(), "abc");
}

fn split_editor() -> (Editor, ViewId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("one two three\n".repeat(10).as_str()), None);
    let first = ed.open_view(doc).unwrap();
    ed.command_line("vsplit");
    let second = ed.focus().unwrap();
    assert_ne!(first, second);
    (ed, first, second)
}

/// A global option change reaches every pane's layout, not only the
/// focused one's (review finding, Stage 7).
#[test]
fn option_changes_reconfigure_every_visible_split() {
    let (mut ed, first, second) = split_editor();
    ed.set_option(Scope::Global, OptionId::SOFT_WRAP, OptionValue::Bool(true))
        .unwrap();
    ed.set_option(Scope::Global, OptionId::TAB_WIDTH, OptionValue::Int(2))
        .unwrap();
    for v in [first, second] {
        let (view, _) = ed.view_document(v).unwrap();
        assert!(view.options().soft_wrap, "{v:?}");
        let config = view.layout().config();
        assert!(config.wrap.is_some(), "{v:?}: {config:?}");
        assert_eq!(config.tab_width.get(), 2, "{v:?}");
    }
}

/// A split copies the view-scoped option values of the view it splits,
/// so its registry agrees with its resolved options, before and after
/// an unrelated refresh (review finding, Stage 7).
#[test]
fn a_split_copies_view_scoped_options() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("a\tb"), None);
    let first = ed.open_view(doc).unwrap();
    ed.set_option(Scope::View(first), OptionId::TAB_WIDTH, OptionValue::Int(2))
        .unwrap();
    ed.command_line("vsplit");
    let second = ed.focus().unwrap();
    let check = |ed: &Editor| {
        let (view, _) = ed.view_document(second).unwrap();
        assert_eq!(view.options().tab_width.get(), 2);
        assert_eq!(
            ed.option(OptionId::TAB_WIDTH, Some(second)),
            Some(OptionValue::Int(2))
        );
    };
    check(&ed);
    ed.set_option(Scope::Global, OptionId::SOFT_WRAP, OptionValue::Bool(true))
        .unwrap();
    check(&ed);
    // The copy is the new view's own: changing it leaves the first alone.
    ed.set_option(
        Scope::View(second),
        OptionId::TAB_WIDTH,
        OptionValue::Int(8),
    )
    .unwrap();
    assert_eq!(
        ed.option(OptionId::TAB_WIDTH, Some(first)),
        Some(OptionValue::Int(2))
    );
}

/// The review's reproduction: 18 `vsplit`s on the widest screen.
#[test]
fn many_splits_on_the_widest_screen_do_not_overflow() {
    let mut ed = Editor::new(u16::MAX, u16::MAX);
    let doc = ed.open(Text::from("abc"), None);
    ed.open_view(doc).unwrap();
    for _ in 0..18 {
        ed.command_line("vsplit");
        ed.command_line("split");
    }
    assert_eq!(ed.tiles().len(), 37);
}

/// Every view on screen is up to date with its document: its layout is
/// of the current revision, its top line is in the text, and its cursor
/// location is where its cursor is now, inside the view (Stage 7c review
/// R2: a sibling split kept the old viewport and cache after an edit).
fn assert_visible_views_current(ed: &Editor) {
    for &(view, _) in ed.tiles() {
        let (v, doc) = ed.view_document(view).unwrap();
        let text = doc.text();
        assert_eq!(
            v.layout().revision(),
            doc.revision(),
            "{view:?}: stale layout"
        );
        assert!(
            v.top() < text.line_count().max(1),
            "{view:?}: top {} of {} lines",
            v.top(),
            text.line_count()
        );
        let head = ed.cursor_position(view).unwrap();
        let loc =
            crate::layout::Layout::locate_from_start(v.layout().config(), text, head).unwrap();
        assert_eq!(v.cursor(), Some(&loc), "{view:?}: cursor location");
        let (width, height) = v.size();
        if v.options().soft_wrap {
            assert!((v.top(), v.top_row()) <= (loc.line, loc.row), "{view:?}");
        } else {
            assert!(
                loc.line >= v.top() && loc.line < v.top() + usize::from(height),
                "{view:?}"
            );
            assert!(
                loc.column >= v.left() && loc.column < v.left() + usize::from(width).max(1),
                "{view:?}: column {} left {}",
                loc.column,
                v.left()
            );
        }
    }
}

/// Two side-by-side views of `s`, both with the cursor at `at`; the
/// second (focused) one in insert mode.
fn shared_split(s: &str, at: usize) -> (Editor, DocumentId, ViewId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let first = ed.open_view(doc).unwrap();
    ed.set_selection(first, Selection::point(at)).unwrap();
    ed.command_line("vsplit");
    let second = ed.focus().unwrap();
    insert_mode(&mut ed, second);
    ed.set_selection(second, Selection::point(at)).unwrap();
    assert_visible_views_current(&ed);
    (ed, doc, first, second)
}

fn replace_all(ed: &mut Editor, view: ViewId, with: &str) {
    let doc = ed.view(view).unwrap().doc();
    let len = ed.document(doc).unwrap().text().byte_len();
    let txn = Transaction::new(ChangeSet::from_edits(len, [(0..len, with)]).unwrap(), None);
    ed.commit(view, txn).unwrap();
}

#[test]
fn deleting_most_of_a_shared_document_keeps_the_sibling_valid() {
    let s = "line\n".repeat(100);
    let (mut ed, _, _, second) = shared_split(&s, s.len());
    replace_all(&mut ed, second, "visible");
    assert_visible_views_current(&ed);
}

#[test]
fn typing_keeps_the_sibling_valid() {
    let s = "line\n".repeat(100);
    let (mut ed, _, first, second) = shared_split(&s, s.len());
    // The sibling looks at the end; the focus types at the start.
    ed.set_selection(second, Selection::point(0)).unwrap();
    for _ in 0..3 {
        ed.handle(&plain(KeyCode::Enter));
    }
    assert_visible_views_current(&ed);
    assert_eq!(ed.view(first).unwrap().cursor().unwrap().line, 103);
}

#[test]
fn undo_and_redo_keep_the_sibling_valid() {
    let s = "line\n".repeat(100);
    let (mut ed, _, _, second) = shared_split(&s, s.len());
    replace_all(&mut ed, second, "visible");
    ed.undo(second).unwrap();
    assert_visible_views_current(&ed);
    ed.redo(second).unwrap();
    assert_visible_views_current(&ed);
}

#[test]
fn a_horizontally_scrolled_sibling_follows_a_shortened_line() {
    let s = "x".repeat(10_000);
    let (mut ed, _, first, second) = shared_split(&s, s.len());
    assert!(ed.view(first).unwrap().left() > 0);
    replace_all(&mut ed, second, "short");
    assert_visible_views_current(&ed);
    // Scrolled back by the least amount that shows the cursor (column 5).
    assert!(ed.view(first).unwrap().left() <= 5);
}

#[test]
fn a_wrapped_sibling_follows_a_shortened_document() {
    let s = "word ".repeat(4_000);
    let mut ed = Editor::new(80, 24);
    ed.set_option(Scope::Global, OptionId::SOFT_WRAP, OptionValue::Bool(true))
        .unwrap();
    let doc = ed.open(Text::from(s.as_str()), None);
    let first = ed.open_view(doc).unwrap();
    ed.set_selection(first, Selection::point(s.len())).unwrap();
    ed.command_line("vsplit");
    let second = ed.focus().unwrap();
    assert!(ed.view(first).unwrap().top_row() > 0);
    replace_all(&mut ed, second, "short");
    assert_visible_views_current(&ed);
}

/// Typing at the end of a long line shown in two panes walks only near
/// the cursor in both: the sibling's layout follows each edit from its
/// marks instead of being left stale for the renderer to lay out from the
/// line start (Stage 7c review R2: 8 ms a frame on a 100,000-byte line).
#[test]
fn typing_on_a_long_line_shown_twice_walks_only_near_the_cursor() {
    use crate::layout::{SPACING, WALKED};
    let s = "x".repeat(100_000);
    let (mut ed, _, _, second) = shared_split(&s, s.len());
    ed.set_selection(second, Selection::point(s.len())).unwrap();
    let walked = || WALKED.with(|w| w.get());
    for c in "hello world, typed at the end of a long line".chars() {
        let start = walked();
        ed.handle(&plain(KeyCode::Char(c)));
        let n = walked() - start;
        assert!(
            n <= 2 * (4 * SPACING + 160),
            "walked {n} graphemes for {c:?}"
        );
        assert_visible_views_current(&ed);
    }
}

fn cx_arg(arg: &str) -> crate::Context<'_> {
    crate::Context {
        view: None,
        count: None,
        arg: Some(arg),
    }
}

/// Stage 7c follow-up review F1: a named command run directly (not
/// through a key) leaves every visible view current.
#[test]
fn a_named_edit_keeps_every_visible_view_current() {
    let (mut ed, _, _, _) = shared_split("abc\ndef", 0);
    ed.run_named("insert-text", &cx_arg("X"));
    assert_visible_views_current(&ed);
}

/// A command composed of native commands, run by name.
#[test]
fn a_composed_command_keeps_every_visible_view_current() {
    let (mut ed, _, _, _) = shared_split("abc\ndef", 0);
    ed.register_command("twice", Owner(3), "", |ed, _| {
        let a = ed.run_named("insert-text", &cx_arg("X"));
        a.or(ed.run_named("insert-text", &cx_arg("Y")))
    })
    .unwrap();
    ed.run_named("twice", &cx_arg(""));
    assert_visible_views_current(&ed);
}

/// A hook that edits after a key was handled (delivered after the key's
/// own view preparation).
#[test]
fn a_hook_edit_after_a_key_keeps_every_visible_view_current() {
    let (mut ed, _, _, _) = shared_split("abc\ndef", 0);
    let fired = std::rc::Rc::new(std::cell::Cell::new(false));
    let once = std::rc::Rc::clone(&fired);
    ed.subscribe(EventKinds::SELECTION, Owner(3), move |ed, _| {
        if once.replace(true) {
            return Effects::default();
        }
        ed.run_named("insert-text", &cx_arg("X"))
    })
    .unwrap();
    ed.handle(&plain(KeyCode::Right));
    assert!(fired.get());
    assert_visible_views_current(&ed);
}

/// The owner's default keys (2026-11-18): in normal mode `H` goes to the
/// first non-blank character (vim `^`) and `L` to the line's end (`$`);
/// Ctrl+C leaves insert mode, and still copies in normal mode.
#[test]
fn h_l_and_ctrl_c_defaults() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("    let x = 1;\nnext\n"), None);
    let view = ed.open_view(doc).unwrap();
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::NORMAL);
    ed.set_selection(view, Selection::point(8)).unwrap();
    ed.handle(&plain(KeyCode::Char('H')));
    assert_eq!(ed.cursor_position(view), Some(4), "H: first non-blank");
    ed.handle(&plain(KeyCode::Char('L')));
    // Normal mode's block covers the last character before the newline.
    assert_eq!(ed.cursor_position(view), Some(13), "L: line end");
    // Ctrl+C in normal mode toggles comments (Helix; Stage 11b-2 T5, it
    // copied before): no language, so it says so and copies nothing.
    ed.set_selection(view, Selection::single(Range::new(4, 7)))
        .unwrap();
    ed.handle(&ctrl(KeyCode::Char('c')));
    assert_eq!(ed.register(), [] as [&str; 0]);
    assert_eq!(ed.message(), "no comment token for this document");
    // In insert mode it returns to normal mode, typing nothing.
    ed.handle(&plain(KeyCode::Char('i')));
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::INSERT);
    let before = ed.document(doc).unwrap().text().to_string();
    ed.handle(&ctrl(KeyCode::Char('c')));
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(ed.document(doc).unwrap().text().to_string(), before);
}
