//! Stage 11b-1 T6: macros, as Helix 25.07.1's `record_macro` and
//! `replay_macro`, with a replay as one undo step per document
//! (DECISIONS 078). The undo cases write the macro to its register, so
//! the recording does not edit the text first.

use super::macros::{macro_notation, parse_macro};
use super::test_keys::{covers, press};
use super::*;
use crate::{Range, Selection};

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn spans(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.anchor(), r.head()))
        .collect()
}

fn select(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)]) {
    let rs = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(rs, 0).unwrap()).unwrap();
}

fn register(ed: &Editor, name: char) -> Vec<String> {
    let v = ed.focus().unwrap();
    ed.read_register(name, v).unwrap_or_default()
}

fn set_macro(ed: &mut Editor, name: char, keys: &str) {
    ed.write_register(name, vec![keys.to_owned()]).unwrap();
}

fn nodes(ed: &Editor, v: ViewId) -> usize {
    ed.view_document(v).unwrap().1.history().nodes().count()
}

#[test]
fn notation_reads_back() {
    let keys = parse_sequence("i x esc C-x ret space minus < > C-< A-> F5 Q").unwrap();
    let notation = macro_notation(&keys);
    assert_eq!(
        notation,
        "ix<esc><C-x><ret><space><minus><lt><gt><C-lt><A-gt><F5>Q"
    );
    let back: Vec<KeyEvent> = parse_macro(&notation)
        .unwrap()
        .into_iter()
        .map(normalize)
        .collect();
    let want: Vec<KeyEvent> = keys.into_iter().map(normalize).collect();
    assert_eq!(back, want);
    // A literal `-` is minus, as in Helix.
    assert_eq!(
        parse_macro("-").unwrap(),
        [KeyEvent::plain(KeyCode::Char('-'))]
    );
    assert!(parse_macro("a>").is_err(), "unmatched >");
    assert!(parse_macro("<C-x").is_err(), "> expected");
    assert!(parse_macro("<nope>").is_err(), "unknown key name");
}

#[test]
fn record_and_replay() {
    let (mut ed, v) = editor("abc");
    press(&mut ed, "Q");
    assert_eq!(ed.recording(), Some('@'));
    assert!(ed.message().contains("recording"), "{}", ed.message());
    press(&mut ed, "i x esc Q");
    assert_eq!(ed.recording(), None);
    assert_eq!(register(&ed, '@'), ["ix<esc>"], "the stopping Q is dropped");
    assert_eq!(text(&ed, v), "xabc");
    press(&mut ed, "q");
    assert_eq!(text(&ed, v), "xxabc");
    press(&mut ed, "3 q");
    assert_eq!(text(&ed, v), "xxxxxabc");
    covers(&ed, &["normal Q", "normal q"]);
}

#[test]
fn named_registers_and_select_mode() {
    let (mut ed, v) = editor("abcdef");
    select(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "\" a Q l Q");
    assert_eq!(register(&ed, 'a'), ["l"]);
    assert!(register(&ed, '@').is_empty(), "@ is untouched");
    press(&mut ed, "\" a q");
    assert_eq!(spans(&ed, v), [(2, 3)]);
    // In select mode: the macro extends.
    press(&mut ed, "v Q l Q");
    assert_eq!(register(&ed, '@'), ["l"]);
    press(&mut ed, "q");
    assert_eq!(spans(&ed, v), [(2, 5)]);
    covers(&ed, &["select Q", "select q"]);
}

/// Review Focus 2: two inserts on two lines replay as one step.
#[test]
fn replay_is_one_undo_step() {
    let (mut ed, v) = editor("one\ntwo\nthree\n");
    select(&mut ed, v, &[(0, 1)]);
    set_macro(&mut ed, '@', "ia<esc>jib<esc>");
    let before = text(&ed, v);
    let selection = spans(&ed, v);
    press(&mut ed, "q");
    // `j` keeps the column: the second insert goes before `w`.
    assert_eq!(text(&ed, v), "aone\ntbwo\nthree\n");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), before, "one undo restores the text exactly");
    // The step's `before`: the selection just before its first commit,
    // which `i` had turned to face its start.
    assert_eq!(selection, [(0, 1)]);
    assert_eq!(spans(&ed, v), [(1, 0)]);
    press(&mut ed, "U");
    assert_eq!(text(&ed, v), "aone\ntbwo\nthree\n", "one redo replays it");
}

/// Review Focus 2: one document edited through two splits is one step.
/// A is the snapshot pane: undo gives the pane that runs it A's selection
/// from just before A's first commit (after `i`, which faces it to its
/// start: `(1, 0)`); other panes are mapped.
#[test]
fn two_panes_of_one_document_are_one_step() {
    let setup = || {
        let mut ed = Editor::new(80, 24);
        let doc = ed.open(Text::from("abc\nxyz\n"), None);
        let a = ed.open_view(doc).unwrap();
        press(&mut ed, "C-w v");
        let b = ed.focus().unwrap();
        assert_ne!(a, b);
        select(&mut ed, b, &[(4, 5)]);
        ed.set_focus(a).unwrap();
        select(&mut ed, a, &[(0, 1)]);
        set_macro(&mut ed, '@', "iX<esc><C-w>wiY<esc>");
        (ed, a, b)
    };
    // `u` in A.
    let (mut ed, a, b) = setup();
    press(&mut ed, "q");
    assert_eq!(text(&ed, a), "Xabc\nYxyz\n");
    assert_eq!(ed.focus(), Some(b));
    let a_end = spans(&ed, a);
    ed.set_focus(a).unwrap();
    press(&mut ed, "u");
    assert_eq!(text(&ed, a), "abc\nxyz\n");
    assert_eq!(spans(&ed, a), [(1, 0)], "A's selection from before");
    // B's own `i` faced it to its start; undo maps it back (the
    // selection change is not undone).
    assert_eq!(spans(&ed, b), [(5, 4)], "B's mapped back");
    press(&mut ed, "U");
    assert_eq!(text(&ed, a), "Xabc\nYxyz\n", "both edits again");
    assert_eq!(spans(&ed, a), a_end, "A's selection from the replay's end");
    // `u` in B gets the snapshot pane's selection too.
    let (mut ed, a, b) = setup();
    press(&mut ed, "q");
    press(&mut ed, "u");
    assert_eq!(ed.focus(), Some(b));
    assert_eq!(text(&ed, b), "abc\nxyz\n");
    assert_eq!(spans(&ed, b), [(1, 0)], "A's pre-replay snapshot");
    assert_eq!(
        spans(&ed, a),
        [(1, 0)],
        "A mapped back (its own `i` faced it)"
    );
}

#[test]
fn replay_over_two_documents_is_one_step_each() {
    let mut ed = Editor::new(80, 24);
    let d1 = ed.open(Text::from("one\n"), None);
    let d2 = ed.open(Text::from("two\n"), None);
    let a = ed.open_view(d1).unwrap();
    select(&mut ed, a, &[(1, 2)]);
    set_macro(&mut ed, '@', "iX<esc>iX<esc>gnlliY<esc>iY<esc>");
    press(&mut ed, "q");
    let c = ed.focus().unwrap();
    assert_eq!(ed.view(c).unwrap().doc(), d2);
    assert_eq!(text(&ed, a), "oXXne\n");
    assert_eq!(text(&ed, c), "twYYo\n");
    // C's selection before its first edit: after `l l` from 0, faced to
    // its start by `i`.
    press(&mut ed, "u");
    assert_eq!(text(&ed, c), "two\n");
    assert_eq!(spans(&ed, c), [(3, 2)]);
    ed.set_focus(a).unwrap();
    press(&mut ed, "u");
    assert_eq!(text(&ed, a), "one\n");
    assert_eq!(spans(&ed, a), [(2, 1)]);
}

/// The snapshot pane closes during the replay, after a later edit made
/// its saved cursor point past the end: redo still works, with that
/// selection mapped through the deletion.
#[test]
fn the_snapshot_pane_closed_during_the_replay() {
    let start = "0123456789".repeat(3);
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(start.as_str()), None);
    let a = ed.open_view(doc).unwrap();
    press(&mut ed, "C-w v");
    let b = ed.focus().unwrap();
    select(&mut ed, b, &[(10, 30)]);
    ed.set_focus(a).unwrap();
    select(&mut ed, a, &[(20, 21)]);
    // In A: replace byte 20; close A; in B: delete 10..30, then insert
    // at the start (so B's own selection differs from A's mapped one).
    set_macro(&mut ed, '@', "rx<C-w>qdggiZ<esc>");
    press(&mut ed, "q");
    assert!(ed.view(a).is_none(), "A closed");
    assert_eq!(ed.focus(), Some(b));
    assert_eq!(text(&ed, b), "Z0123456789");
    press(&mut ed, "u");
    assert_eq!(text(&ed, b), start, "one step");
    assert_eq!(spans(&ed, b), [(20, 21)], "A's pre-replay selection");
    press(&mut ed, "U");
    assert_eq!(ed.message(), "", "redo succeeds");
    assert_eq!(text(&ed, b), "Z0123456789");
    assert_eq!(
        spans(&ed, b),
        [(11, 11)],
        "A's saved cursor, mapped through the deletion and the insert"
    );
}

/// Owner review 6: replaying a register that holds `Q` while recording
/// stopped the live recording, dropped the real replay key and saved an
/// unfinished `"a`. A replay neither starts nor stops a recording.
#[test]
fn review_a_replayed_q_leaves_the_recording_alone() {
    let (mut ed, _) = editor("abc");
    set_macro(&mut ed, 'a', "lQ");
    press(&mut ed, "Q");
    press(&mut ed, "\" a q");
    assert_eq!(ed.recording(), Some('@'), "still recording");
    press(&mut ed, "Q");
    assert_eq!(ed.recording(), None);
    assert_eq!(register(&ed, '@'), ["\"aq"]);
}

/// A recorded limit of the promise: an undo in the macro ends its step.
#[test]
fn an_undo_inside_a_macro_splits_the_step() {
    let (mut ed, v) = editor("abc");
    select(&mut ed, v, &[(0, 1)]);
    let before = nodes(&ed, v);
    set_macro(&mut ed, '@', "ia<esc>uib<esc>");
    press(&mut ed, "q");
    assert_eq!(text(&ed, v), "babc");
    assert_eq!(nodes(&ed, v), before + 2, "two steps");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "abc");
}

#[test]
fn several_cursors() {
    let (mut ed, v) = editor("ab cd ef");
    select(&mut ed, v, &[(0, 1), (3, 4), (6, 7)]);
    set_macro(&mut ed, '@', "iX<esc>");
    press(&mut ed, "q");
    assert_eq!(text(&ed, v), "Xab Xcd Xef");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "ab cd ef");
}

#[test]
fn recursive_replay_is_refused() {
    let (mut ed, v) = editor("abc");
    select(&mut ed, v, &[(0, 1)]);
    set_macro(&mut ed, '@', "iX<esc>qiY<esc>");
    press(&mut ed, "q");
    assert_eq!(text(&ed, v), "XYabc", "the rest still runs");
    // Nested replays of other registers run.
    let (mut ed, v) = editor("abc");
    select(&mut ed, v, &[(0, 1)]);
    set_macro(&mut ed, 'b', "iZ<esc>");
    set_macro(&mut ed, '@', "\"bq\"bq");
    press(&mut ed, "q");
    assert_eq!(text(&ed, v), "ZZabc");
    press(&mut ed, "u");
    assert_eq!(text(&ed, v), "abc", "one step for the outermost replay");
    // The refusal says why.
    let (mut ed, _v) = editor("abc");
    set_macro(&mut ed, '@', "q");
    press(&mut ed, "q");
    assert!(
        ed.message()
            .contains("cannot replay [@]: already replaying it"),
        "{}",
        ed.message()
    );
}

#[test]
fn empty_and_invalid_registers() {
    let (mut ed, v) = editor("abc");
    press(&mut ed, "q");
    assert_eq!(ed.message(), "register [@] is empty");
    set_macro(&mut ed, '@', "i<C-x");
    press(&mut ed, "q");
    assert!(
        ed.message().starts_with("invalid macro: "),
        "{}",
        ed.message()
    );
    assert_eq!(text(&ed, v), "abc", "nothing ran");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
}

#[test]
fn replay_keeps_the_last_message_even_after_a_successful_motion() {
    let (mut ed, v) = editor("abc");
    set_macro(&mut ed, '@', "\".yl");
    press(&mut ed, "q");
    assert_eq!(spans(&ed, v), [(1, 2)], "the motion still ran");
    assert_eq!(ed.message(), "register [.] is read-only");
}

#[test]
fn replay_reports_clipboard_read_errors() {
    let (mut ed, _) = editor("abc");
    press(&mut ed, "\" + q");
    assert!(
        ed.message()
            .contains("this frontend cannot read the system clipboard")
    );
}

#[test]
fn replay_refuses_a_multi_piece_register() {
    let (mut ed, v) = editor("abc");
    ed.write_register('a', vec!["iX<esc>".into(), "iY<esc>".into()])
        .unwrap();
    press(&mut ed, "\" a q");
    assert_eq!(
        text(&ed, v),
        "abc",
        "a macro must be a single register value"
    );
}

#[test]
fn search_inside_a_macro_is_inline() {
    let s = "x ".repeat(find::INLINE_MAX / 2);
    let (mut ed, v) = editor(&s);
    assert!(ed.view_document(v).unwrap().1.text().byte_len() >= find::INLINE_MAX);
    ed.write_register('/', vec!["x".into()]).unwrap();
    select(&mut ed, v, &[(0, 1)]);
    set_macro(&mut ed, '@', "nn");
    press(&mut ed, "q");
    assert_eq!(
        spans(&ed, v),
        [(4, 5)],
        "each n selected before the next key"
    );
    assert!(
        !ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Search(_))),
        "no background search"
    );
    // Outside a replay the same `n` goes to the background.
    press(&mut ed, "n");
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::Search(_)))
    );
}

#[test]
fn paste_events_are_not_recorded() {
    let (mut ed, v) = editor("abc");
    press(&mut ed, "Q");
    ed.handle(&Event::Paste { text: "P".into() });
    assert!(ed.message().contains("not recorded"), "{}", ed.message());
    press(&mut ed, "l Q");
    assert_eq!(text(&ed, v), "aPbc", "the paste itself happened");
    assert_eq!(register(&ed, '@'), ["l"], "keys only");
}
