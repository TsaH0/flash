//! Automatic LSP completion (owner request, built with Stage 11b-2):
//! `auto-completion = true` asks the server after a typing pause in insert
//! mode; time is an input (`handle_at`, `tick_at`), so a replay fires the
//! same requests at the same times.

use super::lsp_calls_tests::{calls, item, reply};
use super::lsp_tests::attached_editor;
use super::*;
use crate::lsp::{CallKind, ReplyBody};
use crate::{Range, Selection};
use std::time::Duration;

fn ms(n: u64) -> Timestamp {
    Timestamp::from_nanos(n * 1_000_000)
}

fn key_at(ed: &mut Editor, keys: &str, at: Timestamp) -> Effects {
    let mut fx = Effects::default();
    for k in parse_sequence(keys).unwrap() {
        fx = fx.or(ed.handle_at(&Event::Key(k), at));
    }
    fx
}

/// "let x = " in insert mode at its end, attached to session 7, with
/// `auto-completion` as given; the requests so far drained.
fn typing(auto: bool) -> (Editor, DocumentId, ViewId) {
    let (mut ed, doc, view) = attached_editor("let x = \n");
    if auto {
        ed.set_option(
            Scope::Global,
            OptionId::AUTO_COMPLETION,
            OptionValue::Bool(true),
        )
        .unwrap();
    }
    ed.set_selection(view, Selection::point(8)).unwrap();
    key_at(&mut ed, "i", ms(0));
    ed.take_requests();
    (ed, doc, view)
}

fn completions(ed: &mut Editor) -> Vec<usize> {
    calls(ed)
        .into_iter()
        .filter(|c| c.kind == CallKind::Completion)
        .map(|c| c.offset)
        .collect()
}

#[test]
fn off_by_default() {
    let (mut ed, _, _) = typing(false);
    key_at(&mut ed, "v e", ms(10));
    assert_eq!(ed.deadline(), None);
    ed.tick_at(ms(5_000));
    assert_eq!(completions(&mut ed), [] as [usize; 0]);
}

#[test]
fn a_pause_after_typing_asks_once() {
    let (mut ed, _, _) = typing(true);
    key_at(&mut ed, "v", ms(10));
    key_at(&mut ed, "e", ms(60));
    // The default pause: 250 ms after the last key.
    assert_eq!(ed.deadline(), Some(ms(310)));
    let fx = ed.tick_at(ms(309));
    assert!(!fx.requests);
    assert_eq!(completions(&mut ed), [] as [usize; 0], "not yet");
    let fx = ed.tick_at(ms(310));
    assert!(fx.requests);
    assert_eq!(completions(&mut ed), [10], "at the cursor");
    assert_eq!(ed.deadline(), None, "once");
    ed.tick_at(ms(2_000));
    assert_eq!(completions(&mut ed), [] as [usize; 0]);
}

#[test]
fn typing_again_moves_the_deadline() {
    let (mut ed, _, _) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    key_at(&mut ed, "c", ms(200));
    assert_eq!(ed.deadline(), Some(ms(450)));
    ed.tick_at(ms(300));
    assert_eq!(completions(&mut ed), [] as [usize; 0]);
    // The option sets the pause.
    ed.set_option(
        Scope::Global,
        OptionId::AUTO_COMPLETION_DELAY_MS,
        OptionValue::Int(100),
    )
    .unwrap();
    key_at(&mut ed, "d", ms(400));
    assert_eq!(ed.deadline(), Some(ms(500)));
}

/// A key arriving after the deadline without a tick in between (a busy
/// loop, a replay): the request is made first, at its time.
#[test]
fn an_overdue_pause_fires_before_the_next_event() {
    let (mut ed, _, _) = typing(true);
    // Esc lands in normal mode on `=`: without this, `cursor-word`'s own
    // pause would be the deadline left (its tests: `occurrence_tests`).
    ed.set_option(
        Scope::Global,
        OptionId::CURSOR_WORD,
        OptionValue::Bool(false),
    )
    .unwrap();
    key_at(&mut ed, "v e", ms(10));
    key_at(&mut ed, "esc", ms(1_000));
    assert_eq!(completions(&mut ed), [10]);
    assert_eq!(ed.deadline(), None);
}

#[test]
fn what_does_not_ask() {
    // One word grapheme before the cursor (Helix's trigger length is 2).
    let (mut ed, _, _) = typing(true);
    key_at(&mut ed, "v", ms(10));
    assert_eq!(ed.deadline(), None, "one grapheme");
    // After a space.
    let (mut ed, _, _) = typing(true);
    key_at(&mut ed, "v e space", ms(10));
    assert_eq!(ed.deadline(), None, "after a space");
    // A motion, leaving insert mode, a focus change: cancelled.
    for after in ["left", "esc"] {
        let (mut ed, _, _) = typing(true);
        key_at(&mut ed, "v e", ms(10));
        key_at(&mut ed, after, ms(20));
        ed.tick_at(ms(1_000));
        assert_eq!(completions(&mut ed), [] as [usize; 0], "{after}");
    }
    let (mut ed, _, view) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    let other = ed.open(Text::from("x"), None);
    ed.open_view(other).unwrap();
    ed.tick_at(ms(1_000));
    assert_eq!(completions(&mut ed), [] as [usize; 0], "focus moved");
    let _ = view;
    // A paste is not typing.
    let (mut ed, _, _) = typing(true);
    ed.handle_at(&Event::Paste { text: "ve".into() }, ms(10));
    assert_eq!(ed.deadline(), None, "a paste");
    // Several cursors.
    let (mut ed, _, view) = typing(true);
    ed.set_selection(
        view,
        Selection::new([Range::point(0), Range::point(8)], 1).unwrap(),
    )
    .unwrap();
    key_at(&mut ed, "v e", ms(10));
    ed.tick_at(ms(1_000));
    assert_eq!(completions(&mut ed), [] as [usize; 0], "several cursors");
    assert!(!ed.message().contains("one cursor"), "quietly");
}

#[test]
fn no_server_session_is_quiet() {
    let (mut ed, doc, _) = typing(true);
    ed.lsp_stopped(doc, 7);
    key_at(&mut ed, "v e", ms(10));
    ed.tick_at(ms(1_000));
    assert_eq!(completions(&mut ed), [] as [usize; 0]);
    assert!(!ed.message().contains("not running"), "{}", ed.message());
    assert!(!ed.message().contains("starting"), "{}", ed.message());
}

#[test]
fn automatic_answers_are_quiet_when_empty_and_dropped_when_stale() {
    let (mut ed, _, _) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    ed.tick_at(ms(1_000));
    let call = calls(&mut ed).pop().unwrap();
    let before = ed.message().to_owned();
    ed.lsp_reply(reply(&call, ReplyBody::Completion(vec![])));
    assert_eq!(
        ed.message(),
        before,
        "no 'no completions' for an automatic ask"
    );
    // A failure is quiet too (the user did not ask).
    key_at(&mut ed, "c", ms(1_100));
    ed.tick_at(ms(2_000));
    let call = calls(&mut ed).pop().unwrap();
    ed.lsp_reply(reply(&call, ReplyBody::Failed("boom".into())));
    assert!(!ed.message().contains("boom"), "{}", ed.message());
    // Items: the popup, as for C-space.
    key_at(&mut ed, "d", ms(2_100));
    ed.tick_at(ms(3_000));
    let call = calls(&mut ed).pop().unwrap();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vecd", None)]),
    ));
    assert!(ed.popup().is_some());
    // An answer after more typing is dropped.
    key_at(&mut ed, "esc i", ms(3_100));
    key_at(&mut ed, "e", ms(3_200));
    ed.tick_at(ms(4_000));
    let call = calls(&mut ed).pop().unwrap();
    key_at(&mut ed, "f", ms(4_010));
    ed.lsp_reply(reply(&call, ReplyBody::Completion(vec![item("x", None)])));
    assert!(ed.popup().is_none(), "the text changed");
}

#[test]
fn the_keys_still_ask_with_it_on() {
    for keys in ["C-space", "C-x"] {
        let (mut ed, _, _) = typing(true);
        key_at(&mut ed, "v e", ms(10));
        key_at(&mut ed, keys, ms(20));
        assert_eq!(completions(&mut ed), [10], "{keys}");
        assert_eq!(ed.deadline(), None, "{keys}: asked already");
        // An empty answer to a key the user pressed is reported.
        let (mut ed2, _, _) = typing(false);
        key_at(&mut ed2, "v e", ms(10));
        key_at(&mut ed2, keys, ms(20));
        let call = calls(&mut ed2).pop().unwrap();
        ed2.lsp_reply(reply(&call, ReplyBody::Completion(vec![])));
        assert_eq!(ed2.message(), "no completions");
    }
    let _ = Duration::ZERO;
}

/// Review of `8fb3eda` (High): a completion answered after `esc`, with the
/// cursor where it was asked, opened its list in normal mode, and `ret`
/// there accepted it instead of running normal mode's `ret`.
#[test]
fn review_a_late_completion_does_not_open_in_normal_mode() {
    for keys in ["", "C-space"] {
        let (mut ed, doc, view) = typing(true);
        key_at(&mut ed, "v e", ms(10));
        if keys.is_empty() {
            ed.tick_at(ms(1_000));
        } else {
            key_at(&mut ed, keys, ms(20));
        }
        let call = calls(&mut ed).pop().unwrap();
        // `esc` in insert mode leaves the cursor where it was (bar to
        // block over the grapheme before it): move it back to the call's.
        key_at(&mut ed, "esc", ms(1_100));
        ed.set_selection(view, Selection::point(call.offset))
            .unwrap();
        assert_eq!(ed.view(view).unwrap().mode(), ModeId::NORMAL);
        ed.lsp_reply(reply(
            &call,
            ReplyBody::Completion(vec![item("vector", None)]),
        ));
        assert!(ed.popup().is_none(), "{keys:?}: no list in normal mode");
        key_at(&mut ed, "ret", ms(1_200));
        let text = ed.document(doc).unwrap().text().to_string();
        assert_eq!(text, "let x = ve\n", "{keys:?}: ret did not accept");
    }
}

/// Review of `8fb3eda` (Medium): typing again and pausing while an
/// automatic ask was outstanding lost the new pause (the old call blocked
/// it, and its answer was then stale).
#[test]
fn review_a_slow_answer_does_not_swallow_the_next_pause() {
    let (mut ed, _, _) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    ed.tick_at(ms(260));
    let old = calls(&mut ed).pop().unwrap();
    key_at(&mut ed, "c", ms(270));
    ed.tick_at(ms(520));
    let mut next = completions(&mut ed);
    ed.lsp_reply(reply(
        &old,
        ReplyBody::Completion(vec![item("vector", None)]),
    ));
    assert!(ed.popup().is_none(), "the old answer is stale");
    ed.tick_at(ms(1_000));
    next.extend(completions(&mut ed));
    assert_eq!(next, [11], "the latest pause asks, once");
}

// ---- Review of `411cae1` ----

/// A save conflict's question while insert mode waits for an answer.
fn conflict_question(ed: &mut Editor, view: ViewId) {
    let doc = ed.view(view).unwrap().doc();
    let node = ed.document(doc).unwrap().history().head();
    ed.saved_node(
        doc,
        "a.rs".into(),
        node,
        Err(crate::file::SaveError::Conflict),
    );
    assert_eq!(ed.input_mode(), ModeId::QUESTION);
}

/// High: a completion answered while the overwrite question was open
/// opened its list over it, and `ret` accepted the completion instead of
/// answering the question.
#[test]
fn review_a_late_completion_does_not_open_over_a_question() {
    let (mut ed, doc, view) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    ed.tick_at(ms(1_000));
    let call = calls(&mut ed).pop().unwrap();
    conflict_question(&mut ed, view);
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::INSERT);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vector", None)]),
    ));
    assert!(ed.popup().is_none(), "no list behind a question");
    key_at(&mut ed, "ret", ms(1_100));
    let text = ed.document(doc).unwrap().text().to_string();
    assert_eq!(text, "let x = ve\n", "ret did not accept a completion");
    // The question still has the keys (it binds y, n, esc, not ret).
    assert_eq!(ed.input_mode(), ModeId::QUESTION);
    // A list already open when the question comes is not used either.
    let (mut ed, doc, view) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    ed.tick_at(ms(1_000));
    let call = calls(&mut ed).pop().unwrap();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vector", None)]),
    ));
    assert!(ed.popup().is_some());
    conflict_question(&mut ed, view);
    assert!(ed.popup().is_none());
    key_at(&mut ed, "ret", ms(1_100));
    let text = ed.document(doc).unwrap().text().to_string();
    assert_eq!(text, "let x = ve\n");
}

/// The pause does not ask while a prompt or question covers insert mode.
#[test]
fn review_the_pause_does_not_ask_behind_a_prompt() {
    let (mut ed, _, view) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    conflict_question(&mut ed, view);
    ed.tick_at(ms(1_000));
    assert_eq!(completions(&mut ed), [] as [usize; 0]);
}

/// Medium: accepting a completion counted as typing, so a pause after it
/// asked again and the next `ret` accepted a second item instead of
/// starting a line.
#[test]
fn review_accepting_does_not_ask_again() {
    let (mut ed, doc, _) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    ed.tick_at(ms(1_000));
    let call = calls(&mut ed).pop().unwrap();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vector", None)]),
    ));
    key_at(&mut ed, "ret", ms(1_100));
    assert_eq!(
        ed.document(doc).unwrap().text().to_string(),
        "let x = vector\n"
    );
    assert_eq!(ed.deadline(), None, "no pause after an accept");
    ed.tick_at(ms(2_000));
    assert_eq!(completions(&mut ed), [] as [usize; 0]);
    key_at(&mut ed, "ret", ms(2_100));
    assert_eq!(
        ed.document(doc).unwrap().text().to_string(),
        "let x = vector\n\n"
    );
    // Typing after the accept asks again, as usual.
    key_at(&mut ed, "a b", ms(2_200));
    assert!(ed.deadline().is_some());
}

/// Leaving insert mode ends its outstanding completion: `esc i` with the
/// cursor back where it was asked does not bring the old answer back.
#[test]
fn review_leaving_the_mode_ends_its_ask() {
    let (mut ed, _, view) = typing(true);
    key_at(&mut ed, "v e", ms(10));
    ed.tick_at(ms(1_000));
    let call = calls(&mut ed).pop().unwrap();
    key_at(&mut ed, "esc i", ms(1_100));
    ed.set_selection(view, Selection::point(call.offset))
        .unwrap();
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::INSERT);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Completion(vec![item("vector", None)]),
    ));
    assert!(ed.popup().is_none());
}
