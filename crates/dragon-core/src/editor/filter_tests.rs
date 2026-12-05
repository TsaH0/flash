//! Stage 11c-1 T5: the selection filters `|`, `A-|`, `!`, `A-!` and `$`,
//! and `esc` / `:filter-stop` (DECISIONS 092, 095). The tests answer the
//! editor's requests by hand: no process runs, and every `FilterDone` is
//! built here.

use std::path::PathBuf;

use super::test_keys::{covers, press};
use super::*;
use crate::run::{
    FilterDone, FilterError, FilterInput, FilterJob, FilterOutput, FilterUse, RunExit, RunId,
};

/// An editor with Dragon's working directory `/work` and one view of `s`
/// at `/proj/a.txt`.
fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some(PathBuf::from("/work")));
    let doc = ed.open(Text::from(s), Some(PathBuf::from("/proj/a.txt")));
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

/// Types `s` key by key (into the prompt, when one is open).
fn typed(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Char(c))));
    }
}

/// Runs a command line, as `:line` and Enter.
fn command(ed: &mut Editor, line: &str) {
    press(ed, ":");
    typed(ed, line);
    press(ed, "ret");
}

/// The run requests queued since the last call (other requests dropped).
fn runs(ed: &mut Editor) -> Vec<Request> {
    ed.take_requests()
        .into_iter()
        .filter(|r| {
            matches!(
                r,
                Request::Filter(_) | Request::Compile(_) | Request::StopRun(_)
            )
        })
        .collect()
}

/// `keys`, then `command` and Enter: the filter it queued. `label` is the
/// prompt's.
fn start(ed: &mut Editor, keys: &str, label: &str, command: &str) -> FilterJob {
    press(ed, keys);
    let prompt = ed.prompt().expect("the filter's prompt");
    assert_eq!(prompt.label(), label);
    assert_eq!(prompt.input(), "");
    typed(ed, command);
    press(ed, "ret");
    assert!(ed.prompt().is_none());
    match runs(ed).as_slice() {
        [Request::Filter(job)] => job.clone(),
        other => panic!("expected one filter, got {other:?}"),
    }
}

fn select(ed: &mut Editor, v: ViewId, ranges: &[(usize, usize)], primary: usize) {
    let ranges = ranges.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(ranges, primary).unwrap())
        .unwrap();
}

fn text_of(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn revision(ed: &Editor, v: ViewId) -> crate::document::Revision {
    ed.view_document(v).unwrap().1.revision()
}

/// The selection's ranges as `(anchor, head)` and its primary index.
fn ranges(ed: &Editor, v: ViewId) -> (Vec<(usize, usize)>, usize) {
    let sel = ed.selection(v).unwrap();
    (
        sel.ranges()
            .iter()
            .map(|r| (r.anchor(), r.head()))
            .collect(),
        sel.primary_index(),
    )
}

/// What `esc` could change: the text, its revision, the selection, the
/// mode and the message.
type State = (
    String,
    crate::document::Revision,
    (Vec<(usize, usize)>, usize),
    ModeId,
    String,
);

fn state(ed: &Editor, v: ViewId) -> State {
    (
        text_of(ed, v),
        revision(ed, v),
        ranges(ed, v),
        ed.view(v).unwrap().mode(),
        ed.message().to_owned(),
    )
}

fn texts(id: RunId, outputs: &[&str]) -> FilterDone {
    FilterDone {
        id,
        result: Ok(FilterOutput::Texts(
            outputs.iter().map(|s| (*s).to_owned()).collect(),
        )),
    }
}

fn failed(id: RunId, error: FilterError) -> FilterDone {
    FilterDone {
        id,
        result: Err(error),
    }
}

fn each(pieces: &[&str]) -> FilterInput {
    FilterInput::Each(pieces.iter().map(|s| (*s).to_owned()).collect())
}

#[test]
fn pipe_replaces_each_selection_in_one_undo_step() {
    let (mut ed, v) = editor("abc def\nxyz\n");
    // `def` is selected backward; `xyz\n` ends in a newline.
    select(&mut ed, v, &[(0, 3), (7, 4), (8, 12)], 1);
    let job = start(&mut ed, "|", "pipe: ", "tr a-z A-Z");
    assert_eq!(job.command, "tr a-z A-Z");
    assert_eq!(job.dir, PathBuf::from("/proj"));
    assert_eq!(job.input, each(&["abc", "def", "xyz\n"]));
    assert_eq!(job.output, FilterUse::Text);
    assert_eq!(ed.message(), "tr a-z A-Z: running");
    // Nothing changes while it runs.
    assert_eq!(text_of(&ed, v), "abc def\nxyz\n");
    let fx = ed.filter_done(texts(job.id, &["ABCD\n", "EF\r\n", "XYZ\n"]));
    assert!(fx.text && fx.selection);
    // An input without a final newline drops one from its output (and a
    // `\r` before it); `xyz\n` keeps its output's.
    assert_eq!(text_of(&ed, v), "ABCD EF\nXYZ\n");
    // Each range covers its output, in its direction; the primary stays.
    assert_eq!(ranges(&ed, v), (vec![(0, 4), (7, 5), (8, 12)], 1));
    assert_eq!(ed.message(), "");
    // One undo step restores every range.
    press(&mut ed, "u");
    assert_eq!(text_of(&ed, v), "abc def\nxyz\n");
    covers(&ed, &["normal |"]);
}

#[test]
fn insert_and_append_use_one_output() {
    // `!`: one run with no input; its output goes before every range.
    let (mut ed, v) = editor("ab cd\n");
    select(&mut ed, v, &[(0, 2), (5, 3)], 0);
    let job = start(&mut ed, "!", "insert-output: ", "printf X");
    assert_eq!(job.input, FilterInput::Once);
    assert_eq!(job.output, FilterUse::Text);
    // The first range's text (`ab`) has no final newline: one is dropped.
    ed.filter_done(texts(job.id, &["X\n"]));
    assert_eq!(text_of(&ed, v), "Xab Xcd\n");
    assert_eq!(ranges(&ed, v), (vec![(0, 1), (5, 4)], 0));
    press(&mut ed, "u");
    assert_eq!(text_of(&ed, v), "ab cd\n");

    // `A-!`: after every range. A first range ending in a newline keeps
    // the output's.
    let (mut ed, v) = editor("ab\ncd\n");
    select(&mut ed, v, &[(0, 3), (6, 3)], 1);
    let job = start(&mut ed, "A-!", "append-output: ", "date");
    assert_eq!(job.input, FilterInput::Once);
    ed.filter_done(texts(job.id, &["X\n"]));
    assert_eq!(text_of(&ed, v), "ab\nX\ncd\nX\n");
    assert_eq!(ranges(&ed, v), (vec![(3, 5), (10, 8)], 1));
    press(&mut ed, "u");
    assert_eq!(text_of(&ed, v), "ab\ncd\n");
    covers(&ed, &["normal A-!"]);
    // The other editor pressed `!`.
    let (mut ed, _) = editor("ab\n");
    start(&mut ed, "!", "insert-output: ", "date");
    covers(&ed, &["normal !"]);
}

#[test]
fn pipe_to_changes_nothing() {
    let (mut ed, v) = editor("abc def\n");
    select(&mut ed, v, &[(0, 3), (4, 7)], 1);
    let job = start(&mut ed, "A-|", "pipe-to: ", "wc -c");
    assert_eq!(job.input, each(&["abc", "def"]));
    assert_eq!(job.output, FilterUse::Discard);
    let before = revision(&ed, v);
    ed.filter_done(FilterDone {
        id: job.id,
        result: Ok(FilterOutput::Discarded),
    });
    assert_eq!(text_of(&ed, v), "abc def\n");
    assert_eq!(revision(&ed, v), before);
    assert_eq!(ranges(&ed, v), (vec![(0, 3), (4, 7)], 1));
    assert_eq!(ed.message(), "");
    covers(&ed, &["normal A-|"]);
}

#[test]
fn keep_pipe_keeps_successes() {
    let statuses = |id, ok: &[bool]| FilterDone {
        id,
        result: Ok(FilterOutput::Statuses(ok.to_vec())),
    };
    let four = [(0, 1), (2, 3), (4, 5), (6, 7)];
    // The primary becomes the first kept range at or after the old one.
    let (mut ed, v) = editor("a b c d\n");
    select(&mut ed, v, &four, 2);
    let job = start(&mut ed, "$", "keep-pipe: ", "grep -q a");
    assert_eq!(job.input, each(&["a", "b", "c", "d"]));
    assert_eq!(job.output, FilterUse::Status);
    let before = revision(&ed, v);
    ed.filter_done(statuses(job.id, &[true, false, false, true]));
    assert_eq!(ranges(&ed, v), (vec![(0, 1), (6, 7)], 1));
    assert_eq!(revision(&ed, v), before);
    assert_eq!(ed.message(), "");
    // None at or after it: the last kept range.
    let (mut ed, v) = editor("a b c d\n");
    select(&mut ed, v, &four, 2);
    let job = start(&mut ed, "$", "keep-pipe: ", "false");
    ed.filter_done(statuses(job.id, &[true, true, false, false]));
    assert_eq!(ranges(&ed, v), (vec![(0, 1), (2, 3)], 1));
    // None kept: the selection stays.
    select(&mut ed, v, &four, 2);
    let job = start(&mut ed, "$", "keep-pipe: ", "false");
    ed.filter_done(statuses(job.id, &[false, false, false, false]));
    assert_eq!(ranges(&ed, v), (four.to_vec(), 2));
    assert_eq!(ed.message(), "no selections remaining");
    covers(&ed, &["normal $"]);
}

#[test]
fn select_mode_has_the_same_filters() {
    let (mut ed, v) = editor("abc def\n");
    select(&mut ed, v, &[(0, 3), (4, 7)], 0);
    press(&mut ed, "v");
    for (keys, label, input, output) in [
        ("|", "pipe: ", each(&["abc", "def"]), FilterUse::Text),
        (
            "A-|",
            "pipe-to: ",
            each(&["abc", "def"]),
            FilterUse::Discard,
        ),
        ("!", "insert-output: ", FilterInput::Once, FilterUse::Text),
        ("A-!", "append-output: ", FilterInput::Once, FilterUse::Text),
        ("$", "keep-pipe: ", each(&["abc", "def"]), FilterUse::Status),
    ] {
        let job = start(&mut ed, keys, label, "cat");
        assert_eq!((job.input, job.output), (input, output), "{keys}");
        assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND, "{keys}");
        press(&mut ed, "esc");
        // `esc` in select mode leaves it, and stops nothing.
        assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL, "{keys}");
        assert!(runs(&mut ed).is_empty(), "{keys}");
        // Ended by the runner, so the next one stops nothing.
        ed.filter_done(failed(job.id, FilterError::Stopped));
        press(&mut ed, "v");
    }
    // `|` applies in select mode, which stays.
    let job = start(&mut ed, "|", "pipe: ", "tr a-z A-Z");
    ed.filter_done(texts(job.id, &["ABC", "DEF"]));
    assert_eq!(text_of(&ed, v), "ABC DEF\n");
    assert_eq!(ranges(&ed, v), (vec![(0, 3), (4, 7)], 0));
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND);
    covers(
        &ed,
        &[
            "select |",
            "select A-|",
            "select !",
            "select A-!",
            "select $",
        ],
    );
}

#[test]
fn enter_on_an_empty_command_runs_nothing() {
    let (mut ed, v) = editor("abc\n");
    press(&mut ed, "| ret");
    assert!(ed.prompt().is_none());
    assert!(runs(&mut ed).is_empty());
    assert_eq!(text_of(&ed, v), "abc\n");
}

#[test]
fn a_stale_revision_applies_nothing() {
    let (mut ed, v) = editor("abc\n");
    select(&mut ed, v, &[(0, 3)], 0);
    let job = start(&mut ed, "|", "pipe: ", "rev");
    // An edit after the start.
    press(&mut ed, "i x esc");
    let edited = text_of(&ed, v);
    assert_eq!(edited, "xabc\n");
    let before = (revision(&ed, v), ranges(&ed, v));
    let fx = ed.filter_done(texts(job.id, &["cba"]));
    assert!(!fx.text);
    assert_eq!(text_of(&ed, v), edited);
    assert_eq!((revision(&ed, v), ranges(&ed, v)), before);
    assert_eq!(ed.message(), "rev: the document changed; nothing applied");
}

#[test]
fn a_failure_says_why_even_after_an_edit() {
    // The stale-edit rule is for results that would apply; a failure
    // applies nothing either way and reports its own reason.
    let (mut ed, v) = editor("abc\n");
    select(&mut ed, v, &[(0, 3)], 0);
    let job = start(&mut ed, "|", "pipe: ", "rev");
    press(&mut ed, "i x esc");
    let before = (text_of(&ed, v), revision(&ed, v), ranges(&ed, v));
    let error = FilterError::Exit {
        index: 0,
        exit: RunExit::Code(1),
        stderr_line: "rev: bad".into(),
    };
    let fx = ed.filter_done(failed(job.id, error));
    assert!(!fx.text);
    assert_eq!(ed.message(), "rev: exited with status 1: rev: bad");
    assert_eq!((text_of(&ed, v), revision(&ed, v), ranges(&ed, v)), before);
    // `A-|` edits nothing, so only its own failure is ever reported.
    let job = start(&mut ed, "A-|", "pipe-to: ", "missing");
    press(&mut ed, "i y esc");
    ed.filter_done(failed(job.id, FilterError::Spawn("No such file".into())));
    assert_eq!(
        ed.message(),
        "missing: could not start sh in /proj: No such file"
    );
}

#[test]
fn a_filter_on_a_closed_document_applies_nothing() {
    let (mut ed, other) = editor("other\n");
    let doc = ed.open(Text::from("abc\n"), Some(PathBuf::from("/proj/b.txt")));
    let v = ed.open_view(doc).unwrap();
    assert_eq!(ed.focus(), Some(v));
    let job = start(&mut ed, "|", "pipe: ", "rev");
    let message = ed.message().to_owned();
    ed.close_document(doc).unwrap();
    assert!(ed.document(doc).is_none());
    assert!(ed.view(v).is_none());
    // Closing the document stops its filter and drops the capture.
    let stops = runs(&mut ed);
    assert!(
        matches!(stops.as_slice(), [Request::StopRun(id)] if *id == job.id),
        "{stops:?}"
    );
    // So a result that was already on its way is discarded.
    let fx = ed.filter_done(texts(job.id, &["cba"]));
    assert!(!fx.text && !fx.message);
    assert_eq!(text_of(&ed, other), "other\n");
    assert_eq!(ed.message(), message);
    // Closing another document stops nothing.
    assert_eq!(ed.focus(), Some(other));
    select(&mut ed, other, &[(0, 6)], 0);
    let job = start(&mut ed, "|", "pipe: ", "rev");
    let third = ed.open(Text::from("x\n"), Some(PathBuf::from("/proj/c.txt")));
    ed.close_document(third).unwrap();
    assert!(runs(&mut ed).is_empty());
    ed.filter_done(texts(job.id, &["rehto\n"]));
    assert_eq!(text_of(&ed, other), "rehto\n");
}

#[test]
fn the_view_closed_still_applies_to_the_document() {
    let (mut ed, v) = editor("abc def\n");
    select(&mut ed, v, &[(0, 1)], 0);
    press(&mut ed, "space w v");
    let split = ed.focus().unwrap();
    assert_ne!(split, v);
    assert_eq!(ed.view(split).unwrap().doc(), ed.view(v).unwrap().doc());
    select(&mut ed, split, &[(4, 7)], 0);
    let job = start(&mut ed, "|", "pipe: ", "tr a-z A-Z");
    press(&mut ed, "space w q");
    assert!(ed.view(split).is_none());
    assert_eq!(ed.focus(), Some(v));
    ed.filter_done(texts(job.id, &["DEFGH"]));
    assert_eq!(text_of(&ed, v), "abc DEFGH\n");
    // The remaining view's selection is only mapped through the edit.
    assert_eq!(ranges(&ed, v), (vec![(0, 1)], 0));
    assert_eq!(ed.message(), "");
}

#[test]
fn one_failing_selection_applies_nothing() {
    let (mut ed, v) = editor("abc def\n");
    select(&mut ed, v, &[(0, 3), (4, 7)], 0);
    let job = start(&mut ed, "|", "pipe: ", "tr x");
    let before = (revision(&ed, v), ranges(&ed, v));
    let error = FilterError::Exit {
        index: 1,
        exit: RunExit::Code(1),
        stderr_line: "tr: missing operand".into(),
    };
    let fx = ed.filter_done(failed(job.id, error));
    assert!(fx.message && !fx.text);
    assert_eq!(text_of(&ed, v), "abc def\n");
    assert_eq!((revision(&ed, v), ranges(&ed, v)), before);
    assert_eq!(
        ed.message(),
        "tr x: exited with status 1: tr: missing operand"
    );
}

#[test]
fn every_failure_says_why() {
    let cases = [
        (
            FilterError::Exit {
                index: 0,
                exit: RunExit::Signal(9),
                stderr_line: "oops".into(),
            },
            "cmd: killed by signal 9: oops",
        ),
        (
            FilterError::Exit {
                index: 0,
                exit: RunExit::Code(2),
                stderr_line: String::new(),
            },
            "cmd: exited with status 2",
        ),
        (
            FilterError::NotUtf8 { index: 0 },
            "cmd: output is not UTF-8",
        ),
        (
            FilterError::Truncated,
            "cmd: output over 16 MiB; nothing applied",
        ),
        (
            FilterError::Spawn("No such file or directory".into()),
            "cmd: could not start sh in /proj: No such file or directory",
        ),
        (FilterError::Stopped, "cmd: stopped; nothing applied"),
    ];
    for (error, message) in cases {
        let (mut ed, v) = editor("abc\n");
        select(&mut ed, v, &[(0, 3)], 0);
        let job = start(&mut ed, "|", "pipe: ", "cmd");
        let before = (revision(&ed, v), ranges(&ed, v));
        ed.filter_done(failed(job.id, error));
        assert_eq!(ed.message(), message);
        assert_eq!(text_of(&ed, v), "abc\n", "{message}");
        assert_eq!((revision(&ed, v), ranges(&ed, v)), before, "{message}");
    }
}

#[test]
fn a_truncated_result_applies_nothing() {
    let (mut ed, v) = editor("abc\n");
    select(&mut ed, v, &[(0, 3)], 0);
    let job = start(&mut ed, "!", "insert-output: ", "yes");
    let before = (revision(&ed, v), ranges(&ed, v));
    ed.filter_done(failed(job.id, FilterError::Truncated));
    assert_eq!(text_of(&ed, v), "abc\n");
    assert_eq!((revision(&ed, v), ranges(&ed, v)), before);
    assert_eq!(ed.message(), "yes: output over 16 MiB; nothing applied");
}

#[test]
fn review_one_output_for_many_selections_is_capped_in_total() {
    // `!` and `A-!` insert one output at every range: the copies count
    // toward the filter cap together, checked before any copy is made.
    let half = crate::run::FILTER_OUTPUT_CAP / 2;
    for keys in ["!", "A-!"] {
        let (mut ed, v) = editor("ab cd\n");
        select(&mut ed, v, &[(0, 2), (3, 5)], 0);
        let label = if keys == "!" {
            "insert-output: "
        } else {
            "append-output: "
        };
        let job = start(&mut ed, keys, label, "big");
        let before = (revision(&ed, v), ranges(&ed, v));
        ed.filter_done(texts(job.id, &[&"x".repeat(half + 1)]));
        let text = text_of(&ed, v);
        assert!(text == "ab cd\n", "{keys}: {} bytes", text.len());
        assert_eq!((revision(&ed, v), ranges(&ed, v)), before, "{keys}");
        assert_eq!(
            ed.message(),
            "big: 2 copies of the output are over 16 MiB; nothing applied",
            "{keys}"
        );
    }
    // At the cap exactly (the dropped final newline does not count), it
    // applies.
    let (mut ed, v) = editor("ab cd\n");
    select(&mut ed, v, &[(0, 2), (3, 5)], 0);
    let job = start(&mut ed, "!", "insert-output: ", "big");
    ed.filter_done(texts(job.id, &[&("x".repeat(half) + "\n")]));
    assert_eq!(text_of(&ed, v).len(), 6 + 2 * half);
}

#[test]
fn stop_applies_nothing() {
    // `esc` in normal mode.
    let (mut ed, v) = editor("abc\n");
    select(&mut ed, v, &[(0, 3)], 0);
    let job = start(&mut ed, "|", "pipe: ", "sleep 9");
    let before = (revision(&ed, v), ranges(&ed, v));
    let fx = press(&mut ed, "esc");
    assert!(fx.requests);
    assert_eq!(runs(&mut ed), vec![Request::StopRun(job.id)]);
    assert_eq!(ed.message(), "sleep 9: stopped; nothing applied");
    // The runner's later `Stopped` changes nothing.
    let fx = ed.filter_done(failed(job.id, FilterError::Stopped));
    assert!(!fx.message && !fx.text);
    assert_eq!(ed.message(), "sleep 9: stopped; nothing applied");
    assert_eq!(text_of(&ed, v), "abc\n");
    assert_eq!((revision(&ed, v), ranges(&ed, v)), before);
    // Once stopped, `esc` is `normal-mode` again.
    press(&mut ed, "esc");
    assert!(runs(&mut ed).is_empty());
    covers(&ed, &["normal esc"]);

    // `:filter-stop`.
    let job = start(&mut ed, "$", "keep-pipe: ", "sleep 9");
    command(&mut ed, "filter-stop");
    assert_eq!(runs(&mut ed), vec![Request::StopRun(job.id)]);
    assert_eq!(ed.message(), "sleep 9: stopped; nothing applied");
    ed.filter_done(failed(job.id, FilterError::Stopped));
    assert_eq!(ed.message(), "sleep 9: stopped; nothing applied");
    assert_eq!((revision(&ed, v), ranges(&ed, v)), before);
    // With none running, it stops nothing.
    command(&mut ed, "filter-stop");
    assert!(runs(&mut ed).is_empty());
}

#[test]
fn a_stopped_filter_ignores_a_success_already_queued() {
    let (mut ed, v) = editor("abc\n");
    select(&mut ed, v, &[(0, 3)], 0);
    let job = start(&mut ed, "|", "pipe: ", "rev");
    let before = (revision(&ed, v), ranges(&ed, v));
    press(&mut ed, "esc");
    assert_eq!(runs(&mut ed), vec![Request::StopRun(job.id)]);
    assert_eq!(ed.message(), "rev: stopped; nothing applied");
    // The worker queued its success before the stop reached it.
    let fx = ed.filter_done(texts(job.id, &["cba"]));
    assert!(!fx.text && !fx.selection && !fx.message);
    assert_eq!(text_of(&ed, v), "abc\n");
    assert_eq!((revision(&ed, v), ranges(&ed, v)), before);
    assert_eq!(ed.message(), "rev: stopped; nothing applied");
}

#[test]
fn esc_without_a_filter_does_what_it_did() {
    let (mut ed, v) = editor("abc def\n");
    select(&mut ed, v, &[(0, 3), (4, 7)], 1);
    let before = state(&ed, v);
    press(&mut ed, "esc");
    assert_eq!(state(&ed, v), before, "esc: as normal-mode in normal mode");
    assert!(runs(&mut ed).is_empty());
    command(&mut ed, "normal-mode");
    assert_eq!(state(&ed, v), before);
    assert!(runs(&mut ed).is_empty());

    // Insert and select mode's `esc` return to normal mode and leave a
    // running filter alone: its result still applies.
    let job = start(&mut ed, "|", "pipe: ", "tr a-z A-Z");
    press(&mut ed, "i");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::INSERT);
    press(&mut ed, "esc");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    press(&mut ed, "v esc");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    assert!(runs(&mut ed).is_empty());
    ed.filter_done(texts(job.id, &["ABC", "DEF"]));
    assert_eq!(text_of(&ed, v), "ABC DEF\n");
    covers(&ed, &["insert esc", "select esc"]);
}

#[test]
fn esc_stops_only_the_focused_documents_filter() {
    let (mut ed, v) = editor("abc\n");
    let job = start(&mut ed, "|", "pipe: ", "rev");
    let doc = ed.open(Text::from("other\n"), None);
    let other = ed.open_view(doc).unwrap();
    assert_eq!(ed.focus(), Some(other));
    press(&mut ed, "esc");
    assert!(runs(&mut ed).is_empty());
    ed.set_focus(v).unwrap();
    press(&mut ed, "esc");
    assert_eq!(runs(&mut ed), vec![Request::StopRun(job.id)]);
}

#[test]
fn a_second_filter_on_the_same_document_stops_the_first() {
    let (mut ed, v) = editor("abc\n");
    select(&mut ed, v, &[(0, 3)], 0);
    let old = start(&mut ed, "|", "pipe: ", "sleep 9");
    press(&mut ed, "|");
    typed(&mut ed, "rev");
    press(&mut ed, "ret");
    let new = match runs(&mut ed).as_slice() {
        [Request::StopRun(id), Request::Filter(new)] if *id == old.id => new.clone(),
        other => panic!("expected a stop then a filter, got {other:?}"),
    };
    assert_ne!(new.id, old.id);
    assert_eq!(ed.message(), "rev: running");
    // The old result is ignored, the new one applies.
    let fx = ed.filter_done(texts(old.id, &["OLD"]));
    assert!(!fx.text && !fx.message);
    assert_eq!(text_of(&ed, v), "abc\n");
    ed.filter_done(texts(new.id, &["cba"]));
    assert_eq!(text_of(&ed, v), "cba\n");
}

#[test]
fn a_filter_on_the_output_document_is_refused() {
    let (mut ed, _) = editor("abc\n");
    press(&mut ed, "space x");
    typed(&mut ed, "make");
    press(&mut ed, "ret");
    runs(&mut ed);
    let out = ed.compilation_doc().unwrap();
    let pane = ed
        .tiles()
        .iter()
        .map(|&(v, _)| v)
        .find(|&v| ed.view(v).unwrap().doc() == out)
        .unwrap();
    ed.set_focus(pane).unwrap();
    for keys in ["|", "!", "A-!"] {
        press(&mut ed, keys);
        assert!(ed.prompt().is_none(), "{keys}");
        assert_eq!(ed.message(), "*compilation* is read-only", "{keys}");
    }
    // Filters that change no text still run there.
    press(&mut ed, "A-|");
    assert_eq!(
        ed.prompt().map(Prompt::kind),
        Some(&PromptKind::Shell(ShellAction::PipeTo))
    );
    press(&mut ed, "esc");
    press(&mut ed, "$");
    assert_eq!(
        ed.prompt().map(Prompt::kind),
        Some(&PromptKind::Shell(ShellAction::Keep))
    );
}

#[test]
fn filters_are_refused_in_a_macro() {
    let (mut ed, v) = editor("abc\n");
    for keys in [
        "|rev<ret>",
        "<A-|>rev<ret>",
        "!date<ret>",
        "<A-!>date<ret>",
        "$true<ret>",
    ] {
        ed.write_register('@', vec![keys.into()]).unwrap();
        press(&mut ed, "q");
        assert_eq!(
            ed.message(),
            "shell commands do not run in macros",
            "{keys}"
        );
        assert!(runs(&mut ed).is_empty(), "{keys}");
        assert!(ed.prompt().is_none(), "{keys}");
        assert_eq!(text_of(&ed, v), "abc\n", "{keys}");
    }
    // A replay starts no filter, so its `esc` stops none of the user's.
    select(&mut ed, v, &[(0, 3)], 0);
    let job = start(&mut ed, "|", "pipe: ", "rev");
    ed.write_register('@', vec!["<esc>".into()]).unwrap();
    press(&mut ed, "q");
    assert!(runs(&mut ed).is_empty());
    ed.filter_done(texts(job.id, &["cba"]));
    assert_eq!(text_of(&ed, v), "cba\n");
}
