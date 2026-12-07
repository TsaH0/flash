//! Stage 10.4: definition, hover and completion through the editor, and
//! the popup (no transport: requests in, replies built by hand).

use super::lsp_tests::{attached_editor, commit_insert, key};
use super::test_keys::press;
use super::*;
use crate::file::{DiskState, Loaded};
use crate::lsp::{Call, CallKind, CompletionItem, Location, PopupContent, Reply, ReplyBody};
use crate::{ChangeSet, LineEnding, Range, Transaction};

/// The requests queued, split into the calls and the rest.
pub(super) fn calls(ed: &mut Editor) -> Vec<Call> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::LspCall(c) => Some(c),
            _ => None,
        })
        .collect()
}

fn one_call(ed: &mut Editor) -> Call {
    let mut c = calls(ed);
    assert_eq!(c.len(), 1, "{c:?}");
    c.pop().unwrap()
}

/// The answer to `call` from session 7 (the session `attached_editor`
/// opens on).
pub(super) fn reply(call: &Call, body: ReplyBody) -> Reply {
    Reply {
        id: call.id,
        session: 7,
        doc: call.doc,
        revision: call.revision,
        body,
    }
}

fn text(ed: &Editor, doc: DocumentId) -> String {
    ed.document(doc).unwrap().text().to_string()
}

fn loaded(s: &str) -> Loaded {
    Loaded {
        text: Text::from(s),
        bom: false,
        lone_crs: crate::lsp::lone_crs(&Text::from(s), 0..s.len()),
        crs: s.matches('\r').count(),
        line_ending: LineEnding::Lf,
        disk: DiskState {
            size: s.len() as u64,
            modified: None,
            hash: 1,
        },
    }
}

pub(super) fn item(label: &str, replace: Option<(usize, usize)>) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        filter: label.into(),
        insert: label.into(),
        replace,
        additional: vec![],
        kind: None,
        detail: None,
        label_detail: None,
        label_description: None,
        resolve_data: None,
        resolved: true,
    }
}

fn hover_text(ed: &Editor) -> Option<&str> {
    match ed.popup()?.content() {
        PopupContent::Hover(t) => Some(t),
        PopupContent::Completion { .. } => None,
    }
}

fn completion_selected(ed: &Editor) -> Option<usize> {
    match ed.popup()?.content() {
        PopupContent::Completion { selected, .. } => Some(*selected),
        PopupContent::Hover(_) => None,
    }
}

// ---- definition ----

#[test]
fn g_d_syncs_then_requests_definition_at_the_cursor() {
    let (mut ed, doc, view) = attached_editor("fn a() {}\nfn b() { a() }\n");
    commit_insert(&mut ed, view, 0, "// x\n");
    ed.set_selection(view, Selection::point(24)).unwrap();
    press(&mut ed, "g d");
    let requests = ed.take_requests();
    let sync = requests
        .iter()
        .position(|r| matches!(r, Request::LspSync { doc: d, .. } if *d == doc));
    let call = requests
        .iter()
        .position(|r| matches!(r, Request::LspCall(_)));
    assert!(
        sync.is_some() && sync < call,
        "the server has the call's revision first: {requests:?}"
    );
    let Request::LspCall(call) = &requests[call.unwrap()] else {
        unreachable!()
    };
    assert_eq!(call.kind, CallKind::Definition);
    assert_eq!(call.doc, doc);
    assert_eq!(call.offset, 24);
    assert_eq!(call.revision, ed.document(doc).unwrap().revision());
}

/// Review: a definition's position is converted with the lone-CR count
/// its document keeps (none scanned for on the main thread): in an open
/// document changed since the revision the server answered for, and in a
/// file loaded for it. For the protocol, a lone CR ends a line.
#[test]
fn a_definition_uses_the_documents_lone_cr_count() {
    let (mut ed, _, a_view) = attached_editor("use b::f;\n");
    let b = ed.open(Text::from("a\rb\nc\n"), Some("b.rs".into()));
    let b_view = ed.open_view(b).unwrap();
    let old = ed.document(b).unwrap().revision();
    let set = ChangeSet::from_edits(6, [(6..6, "d")]).unwrap();
    ed.commit(b_view, Transaction::new(set, None)).unwrap();
    assert_eq!(ed.document(b).unwrap().lone_crs(), 1);
    ed.set_focus(a_view).unwrap();
    let at = |path: &str, open, line, character| {
        ReplyBody::Definition(Some(Location {
            path: path.into(),
            open,
            line,
            character,
            utf16: true,
            end: None,
        }))
    };
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(&call, at("b.rs", Some((b, old, 0)), 2, 0)));
    assert_eq!(ed.focus(), Some(b_view));
    assert_eq!(ed.cursor_position(b_view), Some(4));

    ed.set_focus(a_view).unwrap();
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(&call, at("c.rs", None, 1, 1)));
    ed.opened("c.rs".into(), Ok(loaded("x\ryz\n")));
    assert_eq!(ed.cursor_position(ed.focus().unwrap()), Some(3));
}

#[test]
fn a_definition_in_the_same_document_moves_the_cursor() {
    let (mut ed, doc, view) = attached_editor("fn a() {}\nfn b() { a() }\n");
    ed.set_selection(view, Selection::point(19)).unwrap();
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    let revision = ed.document(doc).unwrap().revision();
    let fx = ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "a.rs".into(),
            open: Some((doc, revision, 3)),
            line: 0,
            character: 3,
            utf16: true,
            end: None,
        })),
    ));
    assert!(fx.selection);
    assert_eq!(ed.cursor_position(view), Some(3));
    // No definition: a message, the cursor stays.
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(&call, ReplyBody::Definition(None)));
    assert_eq!(ed.cursor_position(view), Some(3));
    assert!(ed.message().contains("no definition"), "{}", ed.message());
}

#[test]
fn a_definition_in_a_file_not_open_moves_the_cursor_once_it_loads() {
    let (mut ed, _, view) = attached_editor("use b::f;\n");
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    // UTF-16 character 3 on line 1: after the astral char (2 units) and `a`.
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "b.rs".into(),
            open: None,
            line: 1,
            character: 3,
            utf16: true,
            end: None,
        })),
    ));
    assert_eq!(
        ed.take_requests()
            .into_iter()
            .filter(|r| matches!(r, Request::Open { .. }))
            .collect::<Vec<_>>(),
        [Request::Open {
            path: "b.rs".into(),
            target: OpenTarget {
                visit: Some(ed.navigation),
                ..OpenTarget::default()
            }
        }]
    );
    assert_eq!(ed.focus(), Some(view), "nothing moves before the load");
    ed.opened("b.rs".into(), Ok(loaded("x\n😀ab\r\n")));
    let focus = ed.focus().unwrap();
    assert_ne!(focus, view);
    let (_, document) = ed.view_document(focus).unwrap();
    assert_eq!(document.path(), Some(std::path::Path::new("b.rs")));
    assert_eq!(ed.cursor_position(focus), Some(7));
    // Another file opened later is not moved.
    ed.opened("c.rs".into(), Ok(loaded("one\ntwo\n")));
    assert_eq!(ed.cursor_position(ed.focus().unwrap()), Some(0));
}

#[test]
fn review_an_older_definition_load_does_not_take_the_focus_back() {
    // Owner review 5: `g d` into b.rs (not open) started a load; a newer
    // `g d` jumped within the document; then b.rs loaded and took the
    // focus and the cursor back. The newer jump supersedes the load.
    let (mut ed, doc, view) = attached_editor("fn a() {}\nfn b() { a() }\n");
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "b.rs".into(),
            open: None,
            line: 0,
            character: 1,
            utf16: true,
            end: None,
        })),
    ));
    let target = ed
        .take_requests()
        .into_iter()
        .find_map(|r| match r {
            Request::Open { target, .. } => Some(target),
            _ => None,
        })
        .expect("b.rs is loaded");
    ed.set_selection(view, Selection::point(19)).unwrap();
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    let revision = ed.document(doc).unwrap().revision();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "a.rs".into(),
            open: Some((doc, revision, 3)),
            line: 0,
            character: 3,
            utf16: true,
            end: None,
        })),
    ));
    assert_eq!(ed.cursor_position(view), Some(3));
    ed.opened_at("b.rs".into(), target, Ok(loaded("xy\n")));
    assert_eq!(ed.focus(), Some(view), "the focus stays");
    assert_eq!(ed.cursor_position(view), Some(3));
    // Opened by hand later, b.rs is not moved by the old jump either.
    ed.opened("b.rs".into(), Ok(loaded("xy\n")));
    assert_eq!(ed.cursor_position(ed.focus().unwrap()), Some(0));
}

#[test]
fn a_definition_past_the_line_end_or_the_last_line_is_clamped() {
    let (mut ed, _, _) = attached_editor("x\n");
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "b.rs".into(),
            open: None,
            line: 0,
            character: 99,
            utf16: false,
            end: None,
        })),
    ));
    ed.opened("b.rs".into(), Ok(loaded("ab\r\ncd\n")));
    assert_eq!(
        ed.cursor_position(ed.focus().unwrap()),
        Some(2),
        "before CRLF"
    );
}

#[test]
fn a_definition_in_another_open_document_focuses_its_view() {
    let (mut ed, a_view_doc, a_view) = attached_editor("use b::f;\n");
    let b = ed.open(Text::from("fn f() {}\n"), Some("b.rs".into()));
    let b_view = ed.open_view(b).unwrap();
    ed.set_focus(a_view).unwrap();
    let _ = a_view_doc;
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "b.rs".into(),
            open: None,
            line: 0,
            character: 3,
            utf16: true,
            end: None,
        })),
    ));
    assert_eq!(ed.focus(), Some(b_view));
    assert_eq!(ed.cursor_position(b_view), Some(3));
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Open { .. })),
        "already open: not loaded again"
    );
}

#[test]
fn calls_need_an_attached_document_on_a_running_session() {
    let mut ed = super::lsp_tests::lsp_editor(true);
    let doc = ed.open(Text::from("x"), None);
    ed.open_view(doc).unwrap();
    press(&mut ed, "g d");
    assert!(calls(&mut ed).is_empty());
    assert!(ed.message().contains("language server"), "{}", ed.message());
}

/// Stage 10b (Stage 10 review): a server that gave up for good (it could
/// not start, crashed too often, or refused `initialize`) is reported as
/// such, not as "starting" forever; a later session clears it.
#[test]
fn a_server_that_gave_up_is_not_reported_as_starting() {
    let mut ed = super::lsp_tests::lsp_editor(true);
    let doc = ed.open(Text::from("x"), Some("a.rs".into()));
    ed.open_view(doc).unwrap();
    calls(&mut ed);
    ed.lsp_failed(doc, "could not start: No such file".into());
    press(&mut ed, "space k");
    assert!(calls(&mut ed).is_empty());
    let message = ed.message().to_owned();
    assert!(!message.contains("starting"), "{message}");
    assert!(
        message.contains("not running") && message.contains("No such file"),
        "{message}"
    );
    // A session that attaches later (a reload that reattached) clears it.
    ed.lsp_attached(doc, 3);
    press(&mut ed, "space k");
    assert_eq!(calls(&mut ed).len(), 1);
}

// ---- hover ----

#[test]
fn space_k_shows_hover_until_the_next_key_which_acts_as_usual() {
    let (mut ed, doc, view) = attached_editor("let a = 1;\n");
    ed.set_selection(view, Selection::point(4)).unwrap();
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    assert_eq!(
        (call.kind.clone(), call.offset, call.doc),
        (CallKind::Hover, 4, doc)
    );
    let fx = ed.lsp_reply(reply(&call, ReplyBody::Hover(Some("a: i32".into()))));
    assert!(fx.popup && fx.needs_redraw());
    assert_eq!(hover_text(&ed), Some("a: i32"));
    assert_eq!(ed.popup().unwrap().view(), view);
    let fx = ed.handle(&key('l'));
    assert!(fx.popup);
    assert_eq!(ed.popup().map(|p| p.view()), None);
    assert_eq!(ed.cursor_position(view), Some(5), "the key still moved");
    // Nothing to show: a message, no popup.
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(&call, ReplyBody::Hover(None)));
    assert!(ed.popup().is_none());
    assert!(ed.message().contains("no hover"), "{}", ed.message());
}

#[test]
fn hover_is_dismissed_by_a_cursor_move_an_edit_or_focus() {
    let (mut ed, doc, view) = attached_editor("let a = 1;\n");
    let show = |ed: &mut Editor| {
        press(ed, "space k");
        let call = one_call(ed);
        ed.lsp_reply(reply(&call, ReplyBody::Hover(Some("a: i32".into()))));
        assert!(ed.popup().is_some());
    };
    show(&mut ed);
    ed.set_selection(view, Selection::point(2)).unwrap();
    assert!(ed.popup().is_none(), "cursor moved");
    show(&mut ed);
    let len = ed.document(doc).unwrap().text().byte_len();
    commit_insert(&mut ed, view, len, "x");
    assert!(ed.popup().is_none(), "text changed");
    show(&mut ed);
    let other = ed.open_view(doc).unwrap();
    assert_eq!(ed.focus(), Some(other));
    assert!(ed.popup().is_none(), "focus moved");
}

// ---- stale replies, one rule each ----

#[test]
fn a_reply_after_the_cursor_moved_is_dropped() {
    let (mut ed, _, view) = attached_editor("let a = 1;\n");
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    ed.set_selection(view, Selection::point(4)).unwrap();
    let fx = ed.lsp_reply(reply(&call, ReplyBody::Hover(Some("x".into()))));
    assert!(!fx.popup && ed.popup().is_none());
}

#[test]
fn a_reply_after_the_text_changed_is_dropped() {
    let (mut ed, _, view) = attached_editor("fn a() {}\n");
    ed.set_selection(view, Selection::point(9)).unwrap();
    press(&mut ed, "g d");
    let call = one_call(&mut ed);
    commit_insert(&mut ed, view, 0, "x");
    let before = ed.cursor_position(view);
    assert_eq!(before, Some(10));
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "a.rs".into(),
            open: None,
            line: 0,
            character: 0,
            utf16: true,
            end: None,
        })),
    ));
    assert_eq!(
        ed.cursor_position(view),
        before,
        "not moved: the reply was for older text (stale edits are never remapped)"
    );
}

#[test]
fn a_reply_from_another_session_is_dropped() {
    // Session 7's reply after the server restarted as session 8.
    let (mut ed, doc, _) = attached_editor("let a = 1;\n");
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    ed.lsp_attached(doc, 8);
    let fx = ed.lsp_reply(reply(&call, ReplyBody::Hover(Some("x".into()))));
    assert!(!fx.popup, "session 7's reply after the restart");
    // A reply claiming another session than the call went to.
    let (mut ed, _, _) = attached_editor("let a = 1;\n");
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    let fx = ed.lsp_reply(Reply {
        session: 8,
        ..reply(&call, ReplyBody::Hover(Some("x".into())))
    });
    assert!(!fx.popup, "the call went to session 7");
}

#[test]
fn a_superseded_call_and_a_view_that_lost_focus_drop_their_replies() {
    let (mut ed, doc, view) = attached_editor("let a = 1;\n");
    press(&mut ed, "space k");
    let first = one_call(&mut ed);
    press(&mut ed, "space k");
    let second = one_call(&mut ed);
    assert!(second.id > first.id);
    assert!(
        !ed.lsp_reply(reply(&first, ReplyBody::Hover(Some("old".into()))))
            .popup
    );
    let other = ed.open_view(doc).unwrap();
    assert!(
        !ed.lsp_reply(reply(&second, ReplyBody::Hover(Some("x".into()))))
            .popup
    );
    ed.set_focus(view).unwrap();
    let _ = other;
    // Failures are reported, not shown as a popup.
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(&call, ReplyBody::Failed("timed out".into())));
    assert!(ed.message().contains("timed out"), "{}", ed.message());
}

// ---- completion ----

/// "let x = ve" typed in insert mode, completion asked for at its end.
fn completing() -> (Editor, DocumentId, ViewId, Call) {
    let (mut ed, doc, view) = attached_editor("let x = \n");
    ed.set_selection(view, Selection::point(8)).unwrap();
    press(&mut ed, "i v e");
    assert_eq!(text(&ed, doc), "let x = ve\n");
    press(&mut ed, "C-space");
    let call = one_call(&mut ed);
    assert_eq!((call.kind.clone(), call.offset), (CallKind::Completion, 10));
    (ed, doc, view, call)
}

#[test]
fn completion_with_several_cursors_is_refused() {
    let (mut ed, _, view) = attached_editor("ab\nab\n");
    press(&mut ed, "i");
    ed.set_selection(
        view,
        Selection::new([Range::point(2), Range::point(5)], 0).unwrap(),
    )
    .unwrap();
    press(&mut ed, "C-space");
    assert!(calls(&mut ed).is_empty());
    assert!(ed.message().contains("one cursor"), "{}", ed.message());
}

#[test]
fn completion_selects_and_accepts_as_one_undo_step() {
    let (mut ed, doc, view, call) = completing();
    let fx = ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vec!", Some((8, 10))), item("version", None)]),
    ));
    assert!(fx.popup);
    assert_eq!(completion_selected(&ed), Some(0));
    press(&mut ed, "C-n");
    assert_eq!(completion_selected(&ed), Some(1));
    press(&mut ed, "C-p");
    assert_eq!(completion_selected(&ed), Some(0));
    press(&mut ed, "down");
    assert_eq!(completion_selected(&ed), Some(1));
    press(&mut ed, "down");
    assert_eq!(completion_selected(&ed), Some(0), "wraps");
    press(&mut ed, "up");
    assert_eq!(completion_selected(&ed), Some(1));
    // Accept "version": no edit range, so it replaces the word before the
    // cursor.
    press(&mut ed, "tab");
    assert_eq!(text(&ed, doc), "let x = version\n");
    assert_eq!(ed.cursor_position(view), Some(15));
    assert!(ed.popup().is_none());
    assert_eq!(ed.input_mode(), ModeId::INSERT);
    // One undo removes the completion alone, not the typing before it.
    ed.undo(view).unwrap();
    assert_eq!(text(&ed, doc), "let x = ve\n");
    // Typing after it starts a new undo step.
    ed.redo(view).unwrap();
    press(&mut ed, "z");
    ed.undo(view).unwrap();
    assert_eq!(text(&ed, doc), "let x = version\n");
}

#[test]
fn completion_adds_import_as_one_edit() {
    let (mut ed, doc, view, call) = completing();
    let mut choice = item("vector", None);
    choice.additional = vec![(11..11, "// end".into()), (0..0, "use vector;\n".into())];
    ed.lsp_reply(reply(&call, ReplyBody::Completion(vec![choice])));
    press(&mut ed, "tab");
    assert_eq!(text(&ed, doc), "use vector;\nlet x = vector\n// end");
    assert_eq!(
        ed.cursor_position(view),
        Some("use vector;\nlet x = vector".len())
    );
    ed.undo(view).unwrap();
    assert_eq!(text(&ed, doc), "let x = ve\n");
}

#[test]
fn overlapping_completion_leaves_text_unchanged() {
    let (mut ed, doc, _, call) = completing();
    let mut choice = item("vector", None);
    choice.additional = vec![(0..0, "import;".into()), (7..9, "".into())];
    ed.lsp_reply(reply(&call, ReplyBody::Completion(vec![choice])));
    press(&mut ed, "tab");
    assert_eq!(text(&ed, doc), "let x = ve\n");
}

#[test]
fn accepting_uses_the_items_edit_range() {
    let (mut ed, doc, view, call) = completing();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vec!", Some((8, 10)))]),
    ));
    press(&mut ed, "ret");
    assert_eq!(text(&ed, doc), "let x = vec!\n");
    assert_eq!(ed.cursor_position(view), Some(12));
}

#[test]
fn esc_dismisses_completion_and_other_keys_close_it_and_act() {
    let (mut ed, doc, _, call) = completing();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vec!", None)]),
    ));
    press(&mut ed, "esc");
    assert!(ed.popup().is_none());
    assert_eq!(ed.input_mode(), ModeId::INSERT, "esc only closed the list");
    press(&mut ed, "C-space");
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vec!", None)]),
    ));
    assert!(ed.popup().is_some());
    // Typing a matching word char live-filters the popup without closing it.
    press(&mut ed, "c");
    assert!(ed.popup().is_some());
    assert_eq!(text(&ed, doc), "let x = vec\n", "the key was typed");
    // A non-word char closes the popup and is typed as usual.
    press(&mut ed, "space");
    assert!(ed.popup().is_none());
    assert_eq!(text(&ed, doc), "let x = vec \n", "space closed popup");
}

/// Stage 10b (Stage 10 review): a chord in the completion layer that the
/// next key does not continue runs its prefix's own binding first, as in
/// every other mode, then the key acts as usual.
#[test]
fn a_completion_chord_not_continued_runs_its_prefix_first() {
    let mut ed = super::lsp_tests::lsp_editor(false);
    ed.load_config(
        "test",
        Some(concat!(
            "[options]\nlsp = true\n",
            "[keys.completion]\n",
            "\"C-x\" = \"completion-next\"\n",
            "\"C-x C-a\" = \"completion-dismiss\"\n",
            "\"tab down\" = \"completion-dismiss\"\n",
        )),
    );
    assert_eq!(ed.config_errors(), []);
    let doc = ed.open(Text::from("let x = \n"), Some("a.rs".into()));
    let view = ed.open_view(doc).unwrap();
    super::lsp_tests::lsp_requests(&mut ed);
    ed.lsp_attached(doc, 7);
    ed.set_selection(view, Selection::point(8)).unwrap();
    press(&mut ed, "i v e");
    let open = |ed: &mut Editor| {
        press(ed, "C-space");
        let call = one_call(ed);
        ed.lsp_reply(reply(
            &call,
            ReplyBody::Completion(vec![item("vec!", None), item("version", None)]),
        ));
        assert_eq!(completion_selected(ed), Some(0));
    };
    // C-x then down: completion-next runs, then down moves on again
    // (two items: back to the first).
    open(&mut ed);
    press(&mut ed, "C-x");
    assert_eq!(
        completion_selected(&ed),
        Some(0),
        "C-x waits for a second key"
    );
    press(&mut ed, "down");
    assert_eq!(completion_selected(&ed), Some(0));
    // C-x then a: completion-next runs, then `a` closes the list and is
    // typed.
    press(&mut ed, "C-x a");
    assert!(ed.popup().is_none());
    assert_eq!(text(&ed, doc), "let x = vea\n");
    // tab then x: tab's accept runs (the list closes with the item in
    // place), then `x` is typed.
    press(&mut ed, "backspace");
    open(&mut ed);
    press(&mut ed, "tab x");
    assert!(ed.popup().is_none());
    assert_eq!(text(&ed, doc), "let x = vec!x\n");
}

#[test]
fn an_empty_completion_shows_a_message() {
    let (mut ed, _, _, call) = completing();
    ed.lsp_reply(reply(&call, ReplyBody::Completion(vec![])));
    assert!(ed.popup().is_none());
    assert!(ed.message().contains("no completions"), "{}", ed.message());
}

#[test]
fn a_bad_edit_range_is_refused_without_changing_the_text() {
    let (mut ed, doc, _, call) = completing();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vex", Some((8, 99)))]),
    ));
    press(&mut ed, "tab");
    assert_eq!(text(&ed, doc), "let x = ve\n");
    assert!(ed.popup().is_none());
}

#[test]
fn the_new_keys_are_rebindable_defaults() {
    let ed = Editor::new(10, 10);
    let find = |mode: ModeId, keys: &str| {
        let seq = parse_sequence(keys).unwrap();
        ed.keymap()
            .bindings(mode)
            .into_iter()
            .find(|(k, _)| *k == seq)
            .and_then(|(_, a)| ed.commands().info(a.command).map(|i| i.name.to_owned()))
    };
    assert_eq!(
        find(ModeId::NORMAL, "g d").as_deref(),
        Some("goto-definition")
    );
    assert_eq!(find(ModeId::NORMAL, "space k").as_deref(), Some("hover"));
    assert_eq!(find(ModeId::INSERT, "C-space").as_deref(), Some("complete"));
    assert_eq!(
        find(ModeId::COMPLETION, "tab").as_deref(),
        Some("completion-accept")
    );
    assert_eq!(
        find(ModeId::COMPLETION, "esc").as_deref(),
        Some("completion-dismiss")
    );
}

// ---- Review (2026-11-19): session end, outcomes ----

#[test]
fn a_stopped_session_drops_its_replies_and_diagnostics_at_once() {
    use crate::lsp::{Diagnostic, Diagnostics, Severity};
    let (mut ed, doc, _) = attached_editor("let a = 1;\n");
    let revision = ed.document(doc).unwrap().revision();
    ed.lsp_diagnostics(Diagnostics {
        doc,
        session: 7,
        attachment: ed.document(doc).unwrap().lsp_attachment().unwrap(),
        revision,
        items: vec![Diagnostic {
            start: 0,
            end: 3,
            severity: Severity::Error,
            message: "e".into(),
        }],
        dropped: 0,
    });
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    // Another session's end changes nothing.
    assert!(!ed.lsp_stopped(doc, 6).markers);
    let fx = ed.lsp_stopped(doc, 7);
    assert!(fx.markers, "diagnostics cleared");
    let ns = ed.namespace(LSP_NAMESPACE).unwrap();
    assert_eq!(
        ed.document(doc)
            .unwrap()
            .markers()
            .iter()
            .filter(|m| m.namespace == ns)
            .count(),
        0
    );
    let (fx, outcome) = ed.lsp_reply_outcome(reply(&call, ReplyBody::Hover(Some("x".into()))));
    assert_eq!(outcome, crate::lsp::ReplyOutcome::Stale);
    assert!(!fx.popup);
    // New calls wait for the next session.
    press(&mut ed, "space k");
    assert!(calls(&mut ed).is_empty());
    assert!(ed.message().contains("starting"), "{}", ed.message());
}

#[test]
fn reply_outcomes_say_what_became_of_each_reply() {
    use crate::lsp::ReplyOutcome::{Empty, Failed, Stale, TimedOut, Used};
    let (mut ed, _, view) = attached_editor("let a = 1;\n");
    let ask = |ed: &mut Editor, body: ReplyBody| {
        press(ed, "space k");
        let call = one_call(ed);
        ed.lsp_reply_outcome(reply(&call, body)).1
    };
    assert_eq!(ask(&mut ed, ReplyBody::Hover(Some("a".into()))), Used);
    assert_eq!(ask(&mut ed, ReplyBody::Hover(None)), Empty);
    assert_eq!(ask(&mut ed, ReplyBody::Failed("x".into())), Failed);
    assert_eq!(ask(&mut ed, ReplyBody::TimedOut), TimedOut);
    assert!(
        ed.message().contains("no answer in time"),
        "{}",
        ed.message()
    );
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    ed.set_selection(view, Selection::point(3)).unwrap();
    assert_eq!(
        ed.lsp_reply_outcome(reply(&call, ReplyBody::Hover(Some("a".into()))))
            .1,
        Stale
    );
}

/// Owner's review of 10b (second round, P2): a reattach on the same server
/// session (a language change) makes the old attachment's reply and
/// diagnostics stale: the session alone cannot tell them apart.
#[test]
fn a_reattach_on_the_same_session_drops_the_old_attachments_reply_and_diagnostics() {
    use crate::lsp::{Diagnostic, Diagnostics, Severity};
    let mut ed = super::lsp_tests::lsp_editor(false);
    ed.load_config(
        "a",
        Some(
            "[options]\nlsp = true\n[language-server.both]\ncommand = \"both\"\n\
             [languages.rust]\nlanguage-servers = [\"both\"]\n\
             [languages.toml]\nlanguage-servers = [\"both\"]\n",
        ),
    );
    let doc = ed.open(Text::from("let a = 1;\n"), Some("/w/a.rs".into()));
    ed.open_view(doc).unwrap();
    super::lsp_tests::lsp_requests(&mut ed);
    ed.lsp_attached(doc, 7);
    let old = ed.document(doc).unwrap().lsp_attachment().unwrap();
    press(&mut ed, "space k");
    let call = one_call(&mut ed);
    ed.command_line("language toml");
    super::lsp_tests::lsp_requests(&mut ed);
    // The manager reopens it on the same session.
    ed.lsp_attached(doc, 7);
    assert_ne!(ed.document(doc).unwrap().lsp_attachment(), Some(old));
    let (fx, outcome) = ed.lsp_reply_outcome(reply(&call, ReplyBody::Hover(Some("old".into()))));
    assert_eq!(outcome, crate::lsp::ReplyOutcome::Stale);
    assert!(!fx.popup && ed.popup().is_none());
    let revision = ed.document(doc).unwrap().revision();
    let fx = ed.lsp_diagnostics(Diagnostics {
        doc,
        session: 7,
        attachment: old,
        revision,
        items: vec![Diagnostic {
            start: 0,
            end: 3,
            severity: Severity::Error,
            message: "from the rust attachment".into(),
        }],
        dropped: 0,
    });
    assert!(!fx.markers, "the old attachment's diagnostics are dropped");
}

/// Owner review of 12c: a definition a plugin asked for opens no file when
/// its answer comes, though the plugin is no longer acting then.
#[test]
fn a_plugins_definition_answer_opens_no_file() {
    let (mut ed, _, _) = attached_editor("use b::f;\n");
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("goto-definition", &Context::default()));
    let call = one_call(&mut ed);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Definition(Some(Location {
            path: "b.rs".into(),
            open: None,
            line: 1,
            character: 3,
            utf16: true,
            end: None,
        })),
    ));
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Open { .. }))
    );
    assert_eq!(ed.message(), "plugin p may not open files");
}

// ---- Stage 13c-3 D8: a plugin's language-server calls ----

#[test]
fn a_plugin_call_is_answered_to_its_ticket_beside_the_editors_own() {
    let (mut ed, doc, view) = attached_editor("fn a() {}\n");
    let p = ed.new_owner("p").unwrap();
    // The editor's own hover, then a plugin's request: both go out.
    ed.run_named("hover", &Context::default());
    let hover = one_call(&mut ed);
    let kind = CallKind::PluginRequest {
        method: "custom/thing".into(),
        params: serde_json::json!({ "x": 1 }),
        position: true,
    };
    ed.ask_plugin_lsp(p, 9, view, 3, kind.clone());
    let call = one_call(&mut ed);
    assert_eq!((call.doc, call.offset, &call.kind), (doc, 3, &kind));
    // Its answer goes to the plugin, and the hover is still awaited.
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Json(serde_json::json!({ "ok": true })),
    ));
    assert_eq!(
        ed.take_plugin_answers(),
        [(
            p,
            9,
            IoAnswer::Lsp(Ok(PluginLsp::Json(serde_json::json!({ "ok": true }))))
        )]
    );
    ed.lsp_reply(reply(&hover, ReplyBody::Hover(Some("doc".into()))));
    assert!(ed.popup().is_some(), "the editor's call was not replaced");
    // A failure, a refusal and no server are answered too.
    ed.ask_plugin_lsp(p, 10, view, 0, CallKind::PluginSymbols);
    let symbols = one_call(&mut ed);
    ed.lsp_reply(reply(&symbols, ReplyBody::TimedOut));
    ed.ask_plugin_lsp(p, 11, view, 0, CallKind::PluginSymbols);
    let refused = one_call(&mut ed);
    ed.plugin_lsp_refused(refused.id, "language server busy");
    let plain = ed.open(Text::from("x"), None);
    let pv = ed.open_view(plain).unwrap();
    ed.ask_plugin_lsp(p, 12, pv, 0, CallKind::PluginSymbols);
    let answers: Vec<(u64, String)> = ed
        .take_plugin_answers()
        .into_iter()
        .map(|(_, t, a)| match a {
            IoAnswer::Lsp(Err(why)) => (t, why),
            other => panic!("{other:?}"),
        })
        .collect();
    assert_eq!(
        answers,
        [
            (10, "the language server did not answer in time".to_owned()),
            (11, "language server busy".to_owned()),
            (12, "no language server for this document".to_owned()),
        ]
    );
}

/// A completion item a server resolves lazily (`resolveProvider`).
fn lazy_item(label: &str) -> CompletionItem {
    let mut it = item(label, None);
    it.resolve_data = Some(serde_json::json!({ "label": label }).into());
    it.resolved = false;
    it
}

fn resolve_calls(calls: &[Call]) -> Vec<Call> {
    calls
        .iter()
        .filter(|c| c.kind.is_resolve())
        .cloned()
        .collect()
}

/// Review of the completion upgrade: a list asked for just after a
/// trigger character (an empty word) and answered after more was typed is
/// re-filtered, and accepting replaces what was typed.
#[test]
fn a_late_answer_after_a_trigger_character_is_refiltered() {
    let (mut ed, doc, view) = attached_editor("x\n");
    ed.set_selection(view, Selection::point(1)).unwrap();
    press(&mut ed, "i .");
    calls(&mut ed);
    press(&mut ed, "C-space");
    let call = one_call(&mut ed);
    assert_eq!(call.offset, 2);
    press(&mut ed, "l");
    assert_eq!(text(&ed, doc), "x.l\n");
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("push", Some((2, 2))), item("len", Some((2, 2)))]),
    ));
    let labels: Vec<_> = ed
        .popup()
        .and_then(|p| p.completion_items())
        .map(|(items, _)| items.iter().map(|i| i.label.clone()).collect())
        .unwrap_or_default();
    assert_eq!(labels, ["len"]);
    press(&mut ed, "tab");
    assert_eq!(text(&ed, doc), "x.len\n");
    assert_eq!(ed.cursor_position(view), Some(5));
}

/// An item accepted before its resolve answers gets its auto-import when
/// the answer comes, even if another list asked for a resolve meanwhile.
#[test]
fn an_accepted_items_import_waits_for_its_resolve() {
    let (mut ed, doc, view, call) = completing();
    ed.lsp_capabilities(doc, 7, vec![], true);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![lazy_item("vector")]),
    ));
    let first = resolve_calls(&calls(&mut ed));
    assert_eq!(first.len(), 1, "the selected item is resolved");
    press(&mut ed, "tab");
    assert_eq!(text(&ed, doc), "let x = vector\n");
    assert!(
        resolve_calls(&calls(&mut ed)).is_empty(),
        "the pending resolve is reused"
    );
    // A second list, and its own resolve, before the first answer.
    press(&mut ed, "space v");
    calls(&mut ed);
    press(&mut ed, "C-space");
    let second = one_call(&mut ed);
    ed.lsp_reply(reply(
        &second,
        ReplyBody::Completion(vec![lazy_item("vec")]),
    ));
    assert_eq!(resolve_calls(&calls(&mut ed)).len(), 1);
    press(&mut ed, "esc");
    let mut resolved = item("vector", None);
    resolved.additional = vec![(0..0, "use vector;\n".into())];
    let fx = ed.lsp_reply(reply(
        &first[0],
        ReplyBody::ResolvedCompletion(Box::new(resolved)),
    ));
    assert!(fx.text);
    assert_eq!(text(&ed, doc), "use vector;\nlet x = vector v\n");
    assert!(ed.cursor_position(view).is_some());
}

/// A restarted server's capabilities are its own: the old session's
/// trigger characters and resolve support do not carry over.
#[test]
fn a_new_session_forgets_the_old_servers_capabilities() {
    let (mut ed, doc, _) = attached_editor("x\n");
    ed.lsp_capabilities(doc, 7, vec![".".into()], true);
    let lsp = ed.document(doc).unwrap().lsp_state().unwrap();
    assert_eq!(
        (lsp.trigger_characters.len(), lsp.resolve_provider),
        (1, true)
    );
    ed.lsp_attached(doc, 8);
    let lsp = ed.document(doc).unwrap().lsp_state().unwrap();
    assert!(lsp.trigger_characters.is_empty());
    assert!(!lsp.resolve_provider);
}
