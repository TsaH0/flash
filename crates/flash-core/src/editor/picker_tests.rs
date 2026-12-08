//! Stage 11c-2 T2: the picker component and the pickers with no I/O
//! (DECISIONS 103). The worker is played here: every `PickerMatch`
//! request is ranked with `flash_pick::rank`, as the binary's worker does.

use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

use super::lsp_tests::{attached_editor, batch};
use super::test_keys::{covers, press};
use super::*;
use crate::lsp::Severity;
use crate::picker::{MatchDone, MatchJob, PickTarget, PickerItem, PickerRow};
use crate::{ChangeSet, Range, Selection, Transaction};

/// What the worker answers for `job` (`None`: it was cancelled).
fn rank_job(job: &MatchJob) -> Option<MatchDone> {
    let chunks: Vec<&[PickerItem]> = job.items.iter().map(|c| &c[..]).collect();
    let ranked = flash_pick::rank(&job.query, &chunks, job.limit, &job.cancel)?;
    Some(MatchDone {
        picker: job.picker,
        query_generation: job.query_generation,
        items_generation: job.items_generation,
        covered: job.items.iter().map(|c| c.len()).sum(),
        rows: ranked
            .rows
            .into_iter()
            .map(|r| PickerRow {
                item: r.item,
                highlights: r.highlights,
            })
            .collect(),
        matched: ranked.matched,
    })
}

/// The match jobs `ed` asks for now, without answering them.
fn jobs(ed: &mut Editor) -> (Vec<MatchJob>, Vec<Request>) {
    let mut jobs = Vec::new();
    let mut other = Vec::new();
    for r in ed.take_requests() {
        match r {
            Request::PickerMatch(job) => jobs.push(job),
            r => other.push(r),
        }
    }
    (jobs, other)
}

/// Answers every match job until none is asked for; the other requests.
pub(super) fn settle(ed: &mut Editor) -> Vec<Request> {
    let mut other = Vec::new();
    for _ in 0..8 {
        let (js, rest) = jobs(ed);
        other.extend(rest);
        if js.is_empty() {
            break;
        }
        for job in &js {
            if let Some(done) = rank_job(job) {
                ed.picker_matched(done);
            }
        }
    }
    other
}

/// Presses `keys`, then answers the matches they ask for.
fn key(ed: &mut Editor, keys: &str) -> Vec<Request> {
    press(ed, keys);
    settle(ed)
}

fn typed(ed: &mut Editor, s: &str) {
    for c in s.chars() {
        let k = if c == ' ' {
            "space".to_owned()
        } else {
            c.to_string()
        };
        key(ed, &k);
    }
}

/// The labels of the rows shown.
fn labels(ed: &Editor) -> Vec<String> {
    let p = ed.picker().expect("a picker is open");
    (0..p.rows().len())
        .map(|i| p.item(i).unwrap().label.clone())
        .collect()
}

fn current(ed: &Editor) -> String {
    let p = ed.picker().unwrap();
    p.item(p.cursor()).unwrap().label.clone()
}

/// Three documents at `/w/{a,b,c}.rs`, each in a view; `c` focused last,
/// then `a`.
fn three() -> (Editor, [DocumentId; 3], [ViewId; 3]) {
    let mut ed = Editor::new(80, 24);
    ed.set_working_dir(Some(PathBuf::from("/w")));
    let mut docs = Vec::new();
    let mut views = Vec::new();
    for name in ["a", "b", "c"] {
        let doc = ed.open(
            Text::from(format!("{name} text\n").as_str()),
            Some(PathBuf::from(format!("/w/{name}.rs"))),
        );
        docs.push(doc);
        views.push(ed.open_view(doc).unwrap());
    }
    ed.set_focus(views[0]).unwrap();
    (ed, docs.try_into().unwrap(), views.try_into().unwrap())
}

fn item(label: &str) -> PickerItem {
    PickerItem {
        label: label.into(),
        detail: String::new(),
        target: PickTarget::Command("noop".into()),
    }
}

#[test]
fn space_b_lists_buffers_most_recent_first() {
    let (mut ed, docs, _) = three();
    key(&mut ed, "space b");
    assert_eq!(labels(&ed), ["a.rs", "c.rs", "b.rs"]);
    let p = ed.picker().unwrap();
    assert_eq!((p.matched(), p.total(), p.cursor()), (3, 3, 0));
    // A modified buffer is marked.
    key(&mut ed, "esc");
    let set = ChangeSet::from_edits(7, [(0..0, "x")]).unwrap();
    ed.commit(ed.focus().unwrap(), Transaction::new(set, None))
        .unwrap();
    key(&mut ed, "space b");
    assert_eq!(ed.picker().unwrap().item(0).unwrap().detail, "+");
    assert!(matches!(
        ed.picker().unwrap().item(0).unwrap().target,
        PickTarget::Document(d) if d == docs[0]
    ));
    key(&mut ed, "esc");
    key(&mut ed, "v");
    key(&mut ed, "space b");
    assert!(ed.picker().is_some());
    covers(&ed, &["normal space b", "select space b"]);
}

#[test]
fn typing_filters_and_backspace_widens() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    typed(&mut ed, "b");
    assert_eq!(labels(&ed), ["b.rs"]);
    assert_eq!(ed.picker().unwrap().query(), "b");
    key(&mut ed, "backspace");
    assert_eq!(labels(&ed).len(), 3);
    typed(&mut ed, "zz");
    assert!(labels(&ed).is_empty());
    assert_eq!(ed.picker().unwrap().matched(), 0);
    // `left`, `right` and `del` edit the query.
    key(&mut ed, "left");
    key(&mut ed, "del");
    assert_eq!(ed.picker().unwrap().query(), "z");
}

#[test]
fn next_previous_and_paging_wrap_and_clamp() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    for (keys, want) in [
        ("down", "c.rs"),
        ("tab", "b.rs"),
        ("C-n", "a.rs"),
        ("up", "b.rs"),
        ("S-tab", "c.rs"),
        ("C-p", "a.rs"),
        ("end", "b.rs"),
        ("home", "a.rs"),
        ("pagedown", "b.rs"),
        ("pageup", "a.rs"),
        ("C-d", "b.rs"),
        ("C-u", "a.rs"),
    ] {
        key(&mut ed, keys);
        assert_eq!(current(&ed), want, "after {keys}");
    }
}

#[test]
fn a_page_is_the_rows_drawn() {
    // 24 rows: the status line, the inset, the border, the query and its
    // rule leave 17 rows of list (flash-term draws the same).
    let mut ed = Editor::new(80, 24);
    let items = (0..100).map(|i| item(&format!("i{i:03}"))).collect();
    ed.open_picker(crate::picker::PickerKind::Commands, items);
    settle(&mut ed);
    key(&mut ed, "pagedown");
    assert_eq!(current(&ed), "i017");
    key(&mut ed, "C-d");
    assert_eq!(current(&ed), "i034", "C-d pages as Helix's picker does");
}

#[test]
fn ret_opens_and_closes_a_ret_stays_c_s_and_c_v_split() {
    let (mut ed, docs, views) = three();
    key(&mut ed, "space b");
    typed(&mut ed, "b");
    key(&mut ed, "ret");
    assert!(ed.picker().is_none());
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc, docs[1]);
    key(&mut ed, "space b");
    typed(&mut ed, "c");
    key(&mut ed, "A-ret");
    assert!(ed.picker().is_some(), "A-ret keeps the picker");
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc, docs[2]);
    key(&mut ed, "esc");
    let tiles = ed.tiles().len();
    key(&mut ed, "space b");
    typed(&mut ed, "a");
    key(&mut ed, "C-s");
    assert_eq!(ed.tiles().len(), tiles + 1);
    key(&mut ed, "space b");
    typed(&mut ed, "a");
    key(&mut ed, "C-v");
    assert_eq!(ed.tiles().len(), tiles + 2);
    assert!(ed.picker().is_none());
    let _ = views;
}

#[test]
fn a_stale_result_is_dropped_and_the_cursor_clamped() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    key(&mut ed, "end");
    assert_eq!(ed.picker().unwrap().cursor(), 2);
    // `a` is typed and its job held back; `q` follows before it returns.
    press(&mut ed, "a");
    let (first, _) = jobs(&mut ed);
    press(&mut ed, "q");
    let (second, _) = jobs(&mut ed);
    assert_eq!((first.len(), second.len()), (1, 1));
    // The newer query's result comes first: `aq` matches nothing.
    ed.picker_matched(rank_job(&second[0]).unwrap());
    assert!(labels(&ed).is_empty());
    // The older query's result, arriving late, is ignored.
    ed.picker_matched(MatchDone {
        picker: first[0].picker,
        query_generation: first[0].query_generation,
        items_generation: first[0].items_generation,
        covered: 3,
        rows: vec![PickerRow {
            item: 0,
            highlights: vec![],
        }],
        matched: 1,
    });
    assert!(labels(&ed).is_empty(), "the stale `a` result is dropped");
    // A smaller set clamps the cursor.
    key(&mut ed, "backspace");
    assert_eq!(labels(&ed), ["a.rs"]);
    assert_eq!(ed.picker().unwrap().cursor(), 0);
}

#[test]
fn a_new_query_cancels_the_running_match() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    press(&mut ed, "a");
    let (first, _) = jobs(&mut ed);
    assert!(!first[0].cancel.load(Ordering::Relaxed));
    press(&mut ed, "b");
    assert!(first[0].cancel.load(Ordering::Relaxed));
    let (second, _) = jobs(&mut ed);
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].query, "ab");
}

#[test]
fn new_items_do_not_cancel_a_running_match() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    let picker = ed.picker().unwrap().id();
    let source = ed.picker().unwrap().source();
    press(&mut ed, "r");
    let (first, _) = jobs(&mut ed);
    assert_eq!(first.len(), 1);
    ed.picker_items(picker, source, vec![item("zr1"), item("zr2")]);
    assert!(!first[0].cancel.load(Ordering::Relaxed), "not cancelled");
    let (none, _) = jobs(&mut ed);
    assert!(none.is_empty(), "no second job while one runs");
    ed.picker_matched(rank_job(&first[0]).unwrap());
    assert_eq!(labels(&ed).len(), 3, "the first job's rows show");
    let (again, _) = jobs(&mut ed);
    assert_eq!(again.len(), 1, "then one over all the items");
    assert_eq!(again[0].items.iter().map(|c| c.len()).sum::<usize>(), 5);
    ed.picker_matched(rank_job(&again[0]).unwrap());
    assert_eq!(labels(&ed).len(), 5);
}

#[test]
fn a_result_over_fewer_items_is_shown_until_a_fuller_one() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    let p = ed.picker().unwrap();
    let (picker, source) = (p.id(), p.source());
    ed.picker_items(picker, source, vec![item("x1"), item("x2")]);
    let (js, _) = jobs(&mut ed);
    let full = rank_job(&js[0]).unwrap();
    assert_eq!(full.covered, 5);
    ed.picker_matched(full.clone());
    assert_eq!(labels(&ed).len(), 5);
    // A late result for the same query over fewer items is ignored.
    let fewer = MatchDone {
        covered: 3,
        rows: full.rows[..1].to_vec(),
        matched: 1,
        ..full
    };
    ed.picker_matched(fewer);
    assert_eq!(labels(&ed).len(), 5);
    // A batch from another source is dropped.
    ed.picker_items(picker, source + 1, vec![item("late")]);
    assert_eq!(ed.picker().unwrap().total(), 5);
}

#[test]
fn accepting_a_closed_buffer_says_so() {
    let (mut ed, docs, views) = three();
    key(&mut ed, "space b");
    typed(&mut ed, "b");
    // Closed while the picker is open (a load, a hook).
    ed.close_view(views[1]).unwrap();
    let _ = ed.close_document(docs[1]);
    key(&mut ed, "ret");
    assert!(ed.picker().is_some(), "the picker stays");
    assert_eq!(ed.message(), "that buffer is closed");
}

#[test]
fn picker_paste_does_not_edit_the_buffer() {
    let (mut ed, docs, _) = three();
    let revision = ed.document(docs[0]).unwrap().revision();
    key(&mut ed, "space b");
    ed.handle(&Event::Paste {
        text: "hello".into(),
    });
    assert_eq!(ed.document(docs[0]).unwrap().text().to_string(), "a text\n");
    assert_eq!(ed.document(docs[0]).unwrap().revision(), revision);
    assert_eq!(ed.picker().unwrap().query(), "hello");
}

#[test]
fn picker_accept_waits_for_the_current_query() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    press(&mut ed, "z");
    press(&mut ed, "ret");
    assert!(ed.picker().is_some());
}

#[test]
fn an_accept_before_the_match_runs_when_it_arrives() {
    let (mut ed, docs, _) = three();
    key(&mut ed, "space b");
    // One burst: the query and the accept before any match is back.
    press(&mut ed, "b");
    press(&mut ed, "ret");
    assert!(ed.picker().is_some());
    settle(&mut ed);
    assert!(ed.picker().is_none());
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc, docs[1]);
}

#[test]
fn a_query_edit_after_an_early_accept_cancels_it() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    press(&mut ed, "b");
    press(&mut ed, "ret");
    press(&mut ed, "c");
    settle(&mut ed);
    assert!(ed.picker().is_some());
}

#[test]
fn an_early_accept_with_no_match_does_nothing() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    press(&mut ed, "z");
    press(&mut ed, "ret");
    settle(&mut ed);
    assert!(ed.picker().is_some());
    press(&mut ed, "backspace");
    settle(&mut ed);
    assert!(ed.picker().is_some());
}

#[test]
fn picker_missing_file_keeps_picker_open() {
    let (mut ed, _, _) = three();
    let path = PathBuf::from("/w/gone");
    ed.open_picker(
        crate::picker::PickerKind::Files { here: true },
        vec![PickerItem {
            target: PickTarget::Path(path.clone()),
            ..item("gone")
        }],
    );
    settle(&mut ed);
    let reqs = key(&mut ed, "ret");
    let target = reqs
        .iter()
        .find_map(|r| match r {
            Request::Open { target, .. } => Some(*target),
            _ => None,
        })
        .unwrap();
    ed.opened_at(path.clone(), target, Err(crate::file::LoadError::NotFound));
    assert!(ed.document_at(&path).is_none());
    assert!(ed.picker().is_some());
}

#[test]
fn space_j_lists_jumps_and_opens_one() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("one\ntwo\nthree\n"), Some("/w/j.rs".into()));
    let v = ed.open_view(doc).unwrap();
    ed.set_selection(v, Selection::point(8)).unwrap();
    key(&mut ed, "g g");
    assert_eq!(ed.cursor_position(v), Some(0));
    key(&mut ed, "space j");
    assert_eq!(labels(&ed), ["/w/j.rs:3"]);
    assert_eq!(ed.picker().unwrap().item(0).unwrap().detail, "three");
    key(&mut ed, "ret");
    assert_eq!(ed.cursor_position(v), Some(8));
    // A retained picker must resolve the live jump markers again.
    ed.commit(
        v,
        Transaction::new(ChangeSet::from_edits(14, [(0..0, "++")]).unwrap(), None),
    )
    .unwrap();
    key(&mut ed, "space '");
    key(&mut ed, "ret");
    assert_eq!(ed.cursor_position(v), Some(10));
    covers(&ed, &["normal space j"]);
}

#[test]
fn space_d_and_space_d_upper_list_diagnostics() {
    let (mut ed, doc, v) = attached_editor("aaaa bbbb cccc dddd\n");
    let b = batch(
        &ed,
        doc,
        7,
        &[
            (15, 19, Severity::Warning, "dee"),
            (5, 9, Severity::Error, "bee"),
        ],
    );
    ed.lsp_diagnostics(b);
    key(&mut ed, "space d");
    // Errors first.
    assert_eq!(labels(&ed), ["bee", "dee"]);
    assert_eq!(ed.picker().unwrap().item(0).unwrap().detail, "1:6 error");
    key(&mut ed, "down");
    key(&mut ed, "ret");
    let r = ed.selection(v).unwrap().primary();
    assert_eq!((r.start(), r.end()), (15, 19));
    key(&mut ed, "space D");
    assert_eq!(labels(&ed), ["bee", "dee"]);
    assert!(
        ed.picker()
            .unwrap()
            .item(0)
            .unwrap()
            .detail
            .ends_with("1:6 error"),
        "{}",
        ed.picker().unwrap().item(0).unwrap().detail
    );
    covers(&ed, &["normal space d", "normal space D"]);
}

#[test]
fn space_question_lists_commands_with_keys_and_runs_one() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space ?");
    typed(&mut ed, "extend-mode");
    assert_eq!(current(&ed), "extend-mode");
    let p = ed.picker().unwrap();
    let detail = p.item(p.cursor()).unwrap().detail.clone();
    assert!(detail.starts_with("v  "), "{detail}");
    key(&mut ed, "ret");
    assert!(ed.picker().is_none());
    let v = ed.focus().unwrap();
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND);
    covers(&ed, &["normal space ?"]);
}

#[test]
fn space_quote_reopens_the_last_picker_with_its_query() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    typed(&mut ed, "c");
    key(&mut ed, "esc");
    assert!(ed.picker().is_none());
    key(&mut ed, "space '");
    assert_eq!(ed.picker().unwrap().query(), "c");
    assert_eq!(labels(&ed), ["c.rs"]);
    covers(&ed, &["normal space '"]);
}

#[test]
fn pickers_do_not_open_in_a_macro() {
    let (mut ed, _, _) = three();
    ed.write_register('@', vec!["<space>b".into()]).unwrap();
    press(&mut ed, "q");
    assert!(ed.picker().is_none());
    assert_eq!(ed.message(), "pickers do not run in macros");
}

#[test]
fn esc_and_c_c_close_and_other_keys_go_to_the_query() {
    let (mut ed, docs, _) = three();
    key(&mut ed, "space b");
    // `j`, `space` and `q` are typed, not run.
    typed(&mut ed, "j q");
    assert_eq!(ed.picker().unwrap().query(), "j q");
    assert_eq!(ed.view(ed.focus().unwrap()).unwrap().doc, docs[0]);
    key(&mut ed, "esc");
    assert!(ed.picker().is_none());
    key(&mut ed, "space b");
    key(&mut ed, "C-c");
    assert!(ed.picker().is_none());
    // Nothing was edited.
    assert_eq!(ed.document(docs[0]).unwrap().text().to_string(), "a text\n");
    let _ = Range::point(0);
}

/// Every picker key of this task opens its picker in select mode too, and
/// `esc` there closes the picker, not select mode.
#[test]
fn the_pickers_open_in_select_mode_too() {
    let (mut ed, _, _) = three();
    key(&mut ed, "space b");
    key(&mut ed, "esc");
    key(&mut ed, "v");
    for keys in [
        "space j", "space d", "space D", "space ?", "space '", "space b",
    ] {
        key(&mut ed, keys);
        assert!(ed.picker().is_some(), "{keys}");
        key(&mut ed, "esc");
        assert!(ed.picker().is_none(), "{keys}");
        assert_eq!(ed.view(ed.focus().unwrap()).unwrap().mode(), ModeId::EXTEND);
    }
    covers(
        &ed,
        &[
            "select space j",
            "select space d",
            "select space D",
            "select space ?",
            "select space '",
            "select space b",
        ],
    );
}

// ---- Task 4: the file pickers and file previews ----

/// The walk `reqs` asks for.
fn walk_job(reqs: &[Request]) -> crate::picker::WalkJob {
    reqs.iter()
        .find_map(|r| match r {
            Request::PickerWalk(job) => Some(job.clone()),
            _ => None,
        })
        .expect("a walk")
}

fn file(path: &str) -> PickerItem {
    PickerItem {
        label: path.trim_start_matches("/w/").into(),
        detail: String::new(),
        target: PickTarget::Path(PathBuf::from(path)),
    }
}

#[test]
fn space_f_and_space_f_upper_open_files() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    assert_eq!(
        ed.picker().unwrap().kind(),
        crate::picker::PickerKind::Files { here: false }
    );
    assert_eq!((walk.root.as_path(), walk.here), (Path::new("/w"), false));
    assert_eq!(walk.source, ed.picker().unwrap().source());
    ed.picker_items(
        walk.picker,
        walk.source,
        vec![file("/w/x.rs"), file("/w/y.rs")],
    );
    settle(&mut ed);
    typed(&mut ed, "y");
    let reqs = key(&mut ed, "ret");
    assert!(reqs.iter().any(|r| matches!(
        r,
        Request::Open { path, .. } if path == Path::new("/w/y.rs")
    )));
    // The picker stays until the file is loaded; closed here instead.
    assert!(ed.picker().is_some());
    key(&mut ed, "esc");
    // `space F`: from Flash's working directory.
    let walk = walk_job(&key(&mut ed, "space F"));
    assert!(walk.here);
    key(&mut ed, "esc");
    key(&mut ed, "v");
    walk_job(&key(&mut ed, "space f"));
    key(&mut ed, "esc");
    walk_job(&key(&mut ed, "space F"));
    covers(
        &ed,
        &[
            "normal space f",
            "normal space F",
            "select space f",
            "select space F",
        ],
    );
}

#[test]
fn closing_the_picker_cancels_its_walk() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(walk.picker, walk.source, vec![file("/w/x.rs")]);
    assert!(!walk.cancel.load(Ordering::Relaxed));
    key(&mut ed, "esc");
    assert!(walk.cancel.load(Ordering::Relaxed));
    // A late batch is dropped.
    ed.picker_items(walk.picker, walk.source, vec![file("/w/late.rs")]);
    assert!(ed.picker().is_none());
    // Another picker opening cancels it too.
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.open_picker(crate::picker::PickerKind::Buffers, Vec::new());
    assert!(walk.cancel.load(Ordering::Relaxed));
}

#[test]
fn a_paused_walk_shows_matches_for_the_items_so_far() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(
        walk.picker,
        walk.source,
        vec![file("/w/one.rs"), file("/w/two.rs")],
    );
    settle(&mut ed);
    typed(&mut ed, "tw");
    assert_eq!(labels(&ed), ["two.rs"]);
    // The walk goes on: the row stays, and new matches join it.
    ed.picker_items(
        walk.picker,
        walk.source,
        vec![file("/w/twelve.rs"), file("/w/z.rs")],
    );
    settle(&mut ed);
    assert_eq!(labels(&ed), ["two.rs", "twelve.rs"]);
    assert_eq!(ed.picker().unwrap().total(), 4);
}

#[test]
fn a_file_name_that_is_not_utf8_opens_by_its_path() {
    use std::os::unix::ffi::OsStrExt;
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    let path = PathBuf::from(std::ffi::OsStr::from_bytes(b"/w/caf\xe9.txt"));
    ed.picker_items(
        walk.picker,
        walk.source,
        vec![PickerItem {
            label: path
                .strip_prefix("/w")
                .unwrap()
                .to_string_lossy()
                .into_owned(),
            detail: String::new(),
            target: PickTarget::Path(path.clone()),
        }],
    );
    settle(&mut ed);
    assert_eq!(labels(&ed), ["caf\u{fffd}.txt"]);
    let reqs = key(&mut ed, "ret");
    assert!(reqs.iter().any(|r| matches!(
        r,
        Request::Open { path: p, .. } if *p == path
    )));
}

#[test]
fn a_file_preview_is_asked_once_and_cached() {
    use crate::picker::{Preview, PreviewDone};
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    let items = (0..20).map(|i| file(&format!("/w/f{i:02}"))).collect();
    ed.picker_items(walk.picker, walk.source, items);
    let previews = |reqs: &[Request]| -> Vec<PathBuf> {
        reqs.iter()
            .filter_map(|r| match r {
                Request::PickerPreview(job) => Some(job.path.clone()),
                _ => None,
            })
            .collect()
    };
    assert_eq!(previews(&settle(&mut ed)), [PathBuf::from("/w/f00")]);
    // Asked once until it arrives.
    assert!(previews(&ed.take_requests()).is_empty());
    let done = |path: &str| PreviewDone {
        syntax: None,
        item: None,
        picker: walk.picker,
        path: PathBuf::from(path),
        preview: Preview::Text(Text::from("zero\n")),
    };
    ed.picker_preview(done("/w/f00"));
    assert!(matches!(
        ed.picker().unwrap().preview_of(Path::new("/w/f00")),
        Some(Preview::Text(_))
    ));
    // Each new row asks for its file; at most 16 are kept.
    for i in 1..20 {
        let reqs = key(&mut ed, "down");
        let want = format!("/w/f{i:02}");
        assert_eq!(previews(&reqs), [PathBuf::from(&want)]);
        ed.picker_preview(done(&want));
    }
    let p = ed.picker().unwrap();
    assert!(p.preview_of(Path::new("/w/f19")).is_some());
    assert!(p.preview_of(Path::new("/w/f03")).is_none(), "evicted");
    // Back to a cached one: nothing asked.
    key(&mut ed, "up");
    assert!(previews(&ed.take_requests()).is_empty());
    // C-t hides the preview: nothing asked either.
    key(&mut ed, "C-t");
    key(&mut ed, "home");
    assert!(previews(&ed.take_requests()).is_empty());
}

#[test]
fn a_preview_is_asked_only_when_the_box_has_room() {
    // The box is inset a cell each side: 72 wide needs 74 columns.
    for (width, asked) in [(70, false), (72, false), (73, false), (74, true)] {
        let mut ed = Editor::new(width, 24);
        ed.set_working_dir(Some(PathBuf::from("/w")));
        let walk = walk_job(&key(&mut ed, "space f"));
        ed.picker_items(walk.picker, walk.source, vec![file("/w/x.rs")]);
        let reqs = settle(&mut ed);
        let got = reqs.iter().any(|r| matches!(r, Request::PickerPreview(_)));
        assert_eq!(got, asked, "{width} columns");
    }
}

// ---- Review of Tasks 3-4 (2026-11-27) ----

#[test]
fn a_new_query_puts_the_cursor_on_the_best_row() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(
        walk.picker,
        walk.source,
        vec![file("/w/a-b-c.txt"), file("/w/abc.txt")],
    );
    settle(&mut ed);
    typed(&mut ed, "abc.txt");
    assert_eq!(labels(&ed)[0], "abc.txt");
    assert_eq!(current(&ed), "abc.txt");
}

#[test]
fn more_items_for_the_same_query_keep_the_current_item() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(walk.picker, walk.source, vec![file("/w/xa"), file("/w/xb")]);
    settle(&mut ed);
    typed(&mut ed, "x");
    key(&mut ed, "down");
    assert_eq!(current(&ed), "xb");
    // A better match arrives for the same query: the cursor stays on xb.
    ed.picker_items(walk.picker, walk.source, vec![file("/w/x")]);
    settle(&mut ed);
    assert_eq!(labels(&ed)[0], "x");
    assert_eq!(current(&ed), "xb");
}

/// The open requests in `reqs`.
fn opens(reqs: &[Request]) -> Vec<PathBuf> {
    reqs.iter()
        .filter_map(|r| match r {
            Request::Open { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn an_accept_during_a_walk_waits_for_a_row() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    // `needle ret` before the walk has listed it: a 0/0 result first.
    for k in ["n", "e", "e", "d", "l", "e", "ret"] {
        press(&mut ed, k);
    }
    assert!(opens(&settle(&mut ed)).is_empty());
    assert!(ed.picker().is_some());
    ed.picker_items(walk.picker, walk.source, vec![file("/w/other")]);
    assert!(
        opens(&settle(&mut ed)).is_empty(),
        "no row yet: still waiting"
    );
    ed.picker_items(walk.picker, walk.source, vec![file("/w/needle")]);
    assert_eq!(opens(&settle(&mut ed)), [PathBuf::from("/w/needle")]);
}

#[test]
fn the_end_of_the_walk_runs_an_accept_already_answered() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(walk.picker, walk.source, vec![file("/w/x")]);
    settle(&mut ed);
    // The match for `y` comes back empty while the walk still lists; the
    // walk then ends without a `y`: the accept does nothing, and the
    // picker stays.
    press(&mut ed, "y");
    press(&mut ed, "ret");
    settle(&mut ed);
    assert!(ed.picker().is_some());
    ed.picker_listed(walk.picker, walk.source);
    assert!(opens(&settle(&mut ed)).is_empty());
    assert!(ed.picker().is_some());
    // The accept is spent: a later `y` row does not open by itself.
    ed.picker_items(walk.picker, walk.source, vec![file("/w/y")]);
    assert!(opens(&settle(&mut ed)).is_empty());
    assert!(ed.picker().is_some());
}

#[test]
fn the_walk_ending_before_its_last_items_are_matched_keeps_the_accept() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    press(&mut ed, "n");
    press(&mut ed, "ret");
    // The match over no items comes back: 0 rows, still listing.
    settle(&mut ed);
    // The last items and the end arrive before they are matched.
    ed.picker_items(walk.picker, walk.source, vec![file("/w/needle")]);
    ed.picker_listed(walk.picker, walk.source);
    assert!(ed.picker().is_some());
    assert_eq!(opens(&settle(&mut ed)), [PathBuf::from("/w/needle")]);
}

#[test]
fn an_accept_on_an_empty_result_waits_while_the_walk_lists() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    typed(&mut ed, "needle");
    // 0/0 is shown for `needle` before `ret`.
    assert!(ed.picker().unwrap().rows().is_empty());
    assert!(opens(&key(&mut ed, "ret")).is_empty());
    ed.picker_items(walk.picker, walk.source, vec![file("/w/needle")]);
    assert_eq!(opens(&settle(&mut ed)), [PathBuf::from("/w/needle")]);
}

#[test]
fn an_accept_on_an_empty_settled_result_does_nothing() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_listed(walk.picker, walk.source);
    typed(&mut ed, "needle");
    assert!(opens(&key(&mut ed, "ret")).is_empty());
    // Nothing waits: a later edit back to a matching query opens nothing.
    ed.picker_items(walk.picker, walk.source, vec![file("/w/needle")]);
    assert!(opens(&settle(&mut ed)).is_empty());
}

#[test]
fn a_reopened_picker_whose_walk_was_stopped_is_not_listing() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(walk.picker, walk.source, vec![file("/w/x")]);
    settle(&mut ed);
    assert!(ed.picker().unwrap().listing());
    key(&mut ed, "esc");
    key(&mut ed, "space '");
    assert!(!ed.picker().unwrap().listing());
    // An accept with no row settles against the saved items.
    typed(&mut ed, "zz");
    assert!(opens(&key(&mut ed, "ret")).is_empty());
    press(&mut ed, "backspace");
    press(&mut ed, "backspace");
    assert!(opens(&settle(&mut ed)).is_empty(), "the accept was spent");
}

// ---- Task 5: the language-server pickers ----

/// The language-server calls in `reqs`.
fn lsp_calls(reqs: &[Request]) -> Vec<crate::lsp::Call> {
    reqs.iter()
        .filter_map(|r| match r {
            Request::LspCall(c) => Some(c.clone()),
            _ => None,
        })
        .collect()
}

/// `name`'s place in `doc` of `ed`: bytes `start..end` on line `line`.
fn place(
    ed: &Editor,
    doc: DocumentId,
    line: u32,
    start: usize,
    end: usize,
) -> crate::lsp::Location {
    let text = ed.document(doc).unwrap().text();
    let line_start = text.line_start(line as usize).unwrap();
    crate::lsp::Location {
        path: ed.document(doc).unwrap().path().unwrap().to_owned(),
        open: Some((doc, ed.document(doc).unwrap().revision(), start)),
        line,
        character: (start - line_start) as u32,
        utf16: false,
        end: Some(crate::lsp::LocationEnd {
            line,
            character: (end - line_start) as u32,
            offset: Some(end),
        }),
    }
}

fn symbol(
    name: &str,
    kind: u32,
    container: Option<&str>,
    location: crate::lsp::Location,
) -> Symbol {
    Symbol {
        name: name.into(),
        kind,
        container: container.map(Into::into),
        location,
        extent: None,
    }
}

fn ms(n: u64) -> crate::Timestamp {
    crate::Timestamp::from_nanos(n * 1_000_000)
}

fn type_at(ed: &mut Editor, keys: &str, at: crate::Timestamp) {
    for k in crate::parse_sequence(keys).unwrap() {
        ed.handle_at(&Event::Key(k), at);
    }
}

use super::lsp_calls_tests::reply;
use crate::lsp::{CallKind, ReplyBody, Symbol};

/// A symbol's preview shows all of it (a function's lines, not only its
/// name's), mapped through edits as its name is; accepting it still
/// selects only the name.
#[test]
fn a_symbol_previews_its_whole_extent() {
    let text = "fn alpha() {\n    1\n}\nfn beta() {}\n";
    let (mut ed, doc, view) = attached_editor(text);
    let call = lsp_calls(&key(&mut ed, "space s")).pop().expect("a call");
    let mut whole = place(&ed, doc, 0, 0, 20);
    whole.end = Some(crate::lsp::LocationEnd {
        line: 2,
        character: 1,
        offset: Some(20),
    });
    let alpha = Symbol {
        extent: Some(whole),
        ..symbol("alpha", 12, None, place(&ed, doc, 0, 3, 8))
    };
    let beta = symbol("beta", 12, None, place(&ed, doc, 3, 24, 28));
    ed.lsp_reply(reply(&call, ReplyBody::Symbols(vec![alpha, beta])));
    settle(&mut ed);
    let (d, span, _) = ed.picker_preview_place().unwrap();
    assert_eq!((d, span), (doc, 0..20), "all of `alpha`");
    // A symbol without an extent shows its name's line, as before.
    key(&mut ed, "C-n");
    let (_, span, _) = ed.picker_preview_place().unwrap();
    assert_eq!(span, 24..24);
    key(&mut ed, "C-p");
    // An edit above moves the extent with the text.
    let c = ChangeSet::from_edits(text.len(), [(0..0, "// x\n")]).unwrap();
    ed.commit(view, Transaction::new(c, None)).unwrap();
    let (_, span, _) = ed.picker_preview_place().unwrap();
    assert_eq!(span, 5..25);
    key(&mut ed, "ret");
    let s = ed.selection(view).unwrap().primary();
    assert_eq!((s.anchor(), s.head()), (13, 8), "the name selected");
}

#[test]
fn space_s_lists_symbols() {
    let (mut ed, doc, view) = attached_editor("fn alpha() {}\nfn beta() {}\n");
    let reqs = key(&mut ed, "space s");
    let call = lsp_calls(&reqs).pop().expect("a call");
    assert_eq!(call.kind, CallKind::DocumentSymbols);
    assert!(ed.picker().is_none(), "the picker opens with the answer");
    let symbols = vec![
        symbol("alpha", 12, None, place(&ed, doc, 0, 3, 8)),
        symbol("beta", 12, Some("alpha"), place(&ed, doc, 1, 17, 21)),
    ];
    ed.lsp_reply(reply(&call, ReplyBody::Symbols(symbols)));
    settle(&mut ed);
    assert_eq!(labels(&ed), ["alpha", "beta"]);
    assert_eq!(
        ed.picker().unwrap().item(1).unwrap().detail,
        "function  alpha"
    );
    typed(&mut ed, "bet");
    key(&mut ed, "ret");
    // The name selected, the cursor at its start (Helix flips the range).
    let s = ed.selection(view).unwrap().primary();
    assert_eq!((s.anchor(), s.head()), (21, 17));
    key(&mut ed, "C-o");
    assert_eq!(ed.cursor_position(view), Some(0), "a jump was recorded");
    // Nothing found says so.
    let call = lsp_calls(&key(&mut ed, "space s")).pop().unwrap();
    ed.lsp_reply(reply(&call, ReplyBody::Symbols(Vec::new())));
    assert!(ed.picker().is_none());
    assert_eq!(ed.message(), "no symbols found");
    key(&mut ed, "v");
    assert_eq!(lsp_calls(&key(&mut ed, "space s")).len(), 1);
    covers(&ed, &["normal space s", "select space s"]);
}

#[test]
fn space_s_upper_reasks_after_the_debounce() {
    let (mut ed, doc, view) = attached_editor("fn alpha() {}\nfn beta() {}\n");
    type_at(&mut ed, "space S", ms(1_000));
    let call = lsp_calls(&ed.take_requests()).pop().expect("a call");
    assert_eq!(
        call.kind,
        CallKind::WorkspaceSymbols {
            query: String::new()
        }
    );
    assert_eq!(
        ed.picker().unwrap().kind(),
        crate::picker::PickerKind::WorkspaceSymbols
    );
    let first = vec![symbol("alpha", 12, None, place(&ed, doc, 0, 3, 8))];
    ed.lsp_reply(reply(&call, ReplyBody::Symbols(first)));
    settle(&mut ed);
    assert_eq!(labels(&ed), ["alpha"]);
    // Typing: asked 75 ms after the last change, not before.
    type_at(&mut ed, "b", ms(2_000));
    type_at(&mut ed, "e", ms(2_050));
    assert_eq!(ed.deadline(), Some(ms(2_125)));
    ed.tick_at(ms(2_124));
    assert!(lsp_calls(&settle(&mut ed)).is_empty());
    // The query is the server's: rows are not filtered by it here.
    assert_eq!(labels(&ed), ["alpha"]);
    ed.tick_at(ms(2_125));
    let call = lsp_calls(&ed.take_requests()).pop().expect("asked again");
    assert_eq!(call.kind, CallKind::WorkspaceSymbols { query: "be".into() });
    // `ret` before the answer waits for it.
    type_at(&mut ed, "ret", ms(2_400));
    let second = vec![symbol("beta", 12, None, place(&ed, doc, 1, 17, 21))];
    ed.lsp_reply(reply(&call, ReplyBody::Symbols(second)));
    settle(&mut ed);
    assert!(ed.picker().is_none());
    assert_eq!(ed.selection(view).unwrap().primary().head(), 17);
    key(&mut ed, "v");
    type_at(&mut ed, "space S", ms(3_000));
    assert_eq!(lsp_calls(&ed.take_requests()).len(), 1);
    covers(&ed, &["normal space S", "select space S"]);
}

#[test]
fn a_failed_workspace_query_ends_the_wait() {
    let (mut ed, _, _) = attached_editor("fn alpha() {}\n");
    type_at(&mut ed, "space S", ms(0));
    let call = lsp_calls(&ed.take_requests()).pop().unwrap();
    type_at(&mut ed, "ret", ms(10));
    ed.lsp_reply(reply(&call, ReplyBody::Failed("boom".into())));
    settle(&mut ed);
    assert!(ed.picker().is_some(), "nothing to open, the picker stays");
    assert!(!ed.picker().unwrap().listing());
    assert_eq!(ed.message(), "language server: boom");
}

#[test]
fn g_r_lists_references_and_opens_one() {
    let (mut ed, doc, view) = attached_editor("let x = 1;\nx + x\n");
    ed.set_working_dir(Some(std::env::current_dir().unwrap()));
    ed.set_selection(view, Selection::point(4)).unwrap();
    let call = lsp_calls(&key(&mut ed, "g r")).pop().expect("a call");
    assert_eq!((call.kind.clone(), call.offset), (CallKind::References, 4));
    let elsewhere = crate::lsp::Location {
        path: PathBuf::from("/elsewhere/b.rs"),
        open: None,
        line: 4,
        character: 2,
        utf16: true,
        end: Some(crate::lsp::LocationEnd {
            line: 4,
            character: 3,
            offset: None,
        }),
    };
    let refs = vec![
        place(&ed, doc, 0, 4, 5),
        place(&ed, doc, 1, 11, 12),
        place(&ed, doc, 1, 15, 16),
        elsewhere,
    ];
    ed.lsp_reply(reply(&call, ReplyBody::Locations(refs)));
    settle(&mut ed);
    assert_eq!(
        labels(&ed),
        ["a.rs:1", "a.rs:2", "a.rs:2", "/elsewhere/b.rs:5"]
    );
    assert_eq!(ed.picker().unwrap().item(1).unwrap().detail, "x + x");
    key(&mut ed, "down");
    key(&mut ed, "down");
    key(&mut ed, "ret");
    let s = ed.selection(view).unwrap().primary();
    assert_eq!((s.anchor(), s.head()), (16, 15));
    // A file not open: loaded, then the cursor at the converted place.
    key(&mut ed, "space '");
    settle(&mut ed);
    key(&mut ed, "end");
    let reqs = key(&mut ed, "ret");
    let target = reqs
        .iter()
        .find_map(|r| match r {
            Request::Open { path, target } if path == Path::new("/elsewhere/b.rs") => Some(*target),
            _ => None,
        })
        .expect("an open");
    assert!(ed.picker().is_some(), "until it loads");
    let text = "a\nb\nc\nd\n😀xy\n";
    ed.opened_at(
        PathBuf::from("/elsewhere/b.rs"),
        target,
        Ok(crate::file::Loaded {
            text: Text::from(text),
            bom: false,
            lone_crs: 0,
            crs: 0,
            line_ending: crate::LineEnding::Lf,
            disk: crate::file::DiskState {
                size: text.len() as u64,
                modified: None,
                hash: 1,
            },
        }),
    );
    assert!(ed.picker().is_none());
    let v = ed.focus().unwrap();
    // UTF-16 column 2 is after the emoji: byte 12.
    assert_eq!(ed.cursor_position(v), Some(12));
    key(&mut ed, "C-o");
    assert_eq!(
        ed.view(ed.focus().unwrap()).unwrap().doc,
        doc,
        "jumped back"
    );
    covers(&ed, &["normal g r"]);
}

#[test]
fn g_r_with_one_reference_goes_there_and_none_says_so() {
    let (mut ed, doc, view) = attached_editor("let x = 1;\nx\n");
    let call = lsp_calls(&key(&mut ed, "g r")).pop().unwrap();
    let only = place(&ed, doc, 1, 11, 12);
    ed.lsp_reply(reply(&call, ReplyBody::Locations(vec![only])));
    assert!(ed.picker().is_none());
    let s = ed.selection(view).unwrap().primary();
    assert_eq!((s.anchor(), s.head()), (12, 11));
    key(&mut ed, "v");
    let call = lsp_calls(&key(&mut ed, "g r")).pop().unwrap();
    ed.lsp_reply(reply(&call, ReplyBody::Locations(Vec::new())));
    assert_eq!(ed.message(), "no references found");
    covers(&ed, &["select g r"]);
}

#[test]
fn no_server_says_so() {
    for keys in ["space s", "space S", "g r"] {
        let (mut ed, _, _) = three();
        let reqs = key(&mut ed, keys);
        assert!(lsp_calls(&reqs).is_empty(), "{keys}");
        assert!(ed.picker().is_none(), "{keys}");
        assert_eq!(
            ed.message(),
            "no language server for this document",
            "{keys}"
        );
    }
}

// ---- Review of Task 5 (2026-11-27) ----

#[test]
fn a_late_answer_for_an_older_workspace_query_is_dropped() {
    let (mut ed, doc, view) = attached_editor("fn alpha() {}\nfn beta() {}\n");
    type_at(&mut ed, "space S", ms(1_000));
    let first = lsp_calls(&ed.take_requests()).pop().unwrap();
    // `b ret` before the empty query's answer; it lands in the debounce.
    type_at(&mut ed, "b", ms(1_010));
    type_at(&mut ed, "ret", ms(1_020));
    let old = vec![symbol("alpha", 12, None, place(&ed, doc, 0, 3, 8))];
    ed.lsp_reply(reply(&first, ReplyBody::Symbols(old)));
    settle(&mut ed);
    assert!(ed.picker().is_some(), "not opened from the old answer");
    ed.tick_at(ms(1_285));
    let call = lsp_calls(&ed.take_requests()).pop().expect("b is asked");
    assert_eq!(call.kind, CallKind::WorkspaceSymbols { query: "b".into() });
    let new = vec![symbol("beta", 12, None, place(&ed, doc, 1, 17, 21))];
    ed.lsp_reply(reply(&call, ReplyBody::Symbols(new)));
    settle(&mut ed);
    assert!(ed.picker().is_none());
    assert_eq!(ed.selection(view).unwrap().primary().head(), 17);
}

#[test]
fn a_failed_workspace_query_does_not_open_the_older_rows() {
    let (mut ed, doc, view) = attached_editor("fn alpha() {}\nfn beta() {}\n");
    type_at(&mut ed, "space S", ms(0));
    let first = lsp_calls(&ed.take_requests()).pop().unwrap();
    let old = vec![symbol("alpha", 12, None, place(&ed, doc, 0, 3, 8))];
    ed.lsp_reply(reply(&first, ReplyBody::Symbols(old)));
    settle(&mut ed);
    type_at(&mut ed, "b", ms(100));
    type_at(&mut ed, "ret", ms(110));
    ed.tick_at(ms(375));
    // The local match for `b` is answered too (its rows: alpha's answer).
    let call = lsp_calls(&settle(&mut ed)).pop().unwrap();
    assert_eq!(labels(&ed), ["alpha"]);
    ed.lsp_reply(reply(&call, ReplyBody::TimedOut));
    settle(&mut ed);
    assert!(ed.picker().is_some());
    assert_eq!(ed.cursor_position(view), Some(0));
    // Nor does a later `ret`: alpha answered another query.
    type_at(&mut ed, "ret", ms(500));
    settle(&mut ed);
    assert!(ed.picker().is_some());
    assert_eq!(ed.cursor_position(view), Some(0));
}

#[test]
fn symbols_answered_after_an_edit_are_mapped_forward() {
    let (mut ed, doc, view) = attached_editor("fn alpha() {}\n");
    let call = lsp_calls(&key(&mut ed, "space s")).pop().unwrap();
    let at_call = place(&ed, doc, 0, 3, 8);
    // An edit before the answer: two bytes before the name.
    ed.commit(
        view,
        Transaction::new(ChangeSet::from_edits(14, [(0..0, "//")]).unwrap(), None),
    )
    .unwrap();
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Symbols(vec![symbol("alpha", 12, None, at_call)]),
    ));
    settle(&mut ed);
    assert_eq!(labels(&ed), ["alpha"]);
    key(&mut ed, "ret");
    let s = ed.selection(view).unwrap().primary();
    assert_eq!((s.anchor(), s.head()), (10, 5));
}

#[test]
fn a_reopened_symbol_picker_maps_its_places_through_edits() {
    let (mut ed, doc, view) = attached_editor("fn alpha() {}\n");
    let call = lsp_calls(&key(&mut ed, "space s")).pop().unwrap();
    let at = place(&ed, doc, 0, 3, 8);
    ed.lsp_reply(reply(
        &call,
        ReplyBody::Symbols(vec![symbol("alpha", 12, None, at)]),
    ));
    settle(&mut ed);
    key(&mut ed, "esc");
    // One byte before the name (same line): the old column is now `" a"`.
    ed.commit(
        view,
        Transaction::new(ChangeSet::from_edits(14, [(3..3, "x")]).unwrap(), None),
    )
    .unwrap();
    key(&mut ed, "space '");
    settle(&mut ed);
    key(&mut ed, "ret");
    let s = ed.selection(view).unwrap().primary();
    assert_eq!((s.anchor(), s.head()), (9, 4), "still `alpha`");
}

#[test]
fn a_ranking_of_replaced_items_is_dropped() {
    let (mut ed, doc, _) = attached_editor("fn alpha() {}\nfn beta() {}\n");
    type_at(&mut ed, "space S", ms(0));
    let first = lsp_calls(&ed.take_requests()).pop().unwrap();
    let two = vec![
        symbol("alpha", 12, None, place(&ed, doc, 0, 3, 8)),
        symbol("beta", 12, None, place(&ed, doc, 1, 17, 21)),
    ];
    ed.lsp_reply(reply(&first, ReplyBody::Symbols(two)));
    settle(&mut ed);
    type_at(&mut ed, "z", ms(100));
    // The ranking of the two old items for `z` is computed, not yet back.
    let (old_jobs, _) = jobs(&mut ed);
    assert_eq!(old_jobs.len(), 1);
    // It finishes before the new answer replaces the items.
    let old = rank_job(&old_jobs[0]).unwrap();
    assert_eq!(old.covered, 2);
    ed.tick_at(ms(375));
    let call = lsp_calls(&ed.take_requests()).pop().unwrap();
    ed.lsp_reply(reply(&call, ReplyBody::Symbols(Vec::new())));
    // It lands after the replacement: dropped.
    ed.picker_matched(old);
    settle(&mut ed);
    let p = ed.picker().unwrap();
    assert_eq!((p.matched(), p.total()), (0, 0));
    assert!(p.rows().is_empty());
}

#[test]
fn a_dropped_old_ranking_does_not_unmark_the_running_one() {
    let (mut ed, doc, _) = attached_editor("fn alpha() {}\nfn beta() {}\n");
    type_at(&mut ed, "space S", ms(0));
    let first = lsp_calls(&ed.take_requests()).pop().unwrap();
    let two = vec![
        symbol("alpha", 12, None, place(&ed, doc, 0, 3, 8)),
        symbol("beta", 12, None, place(&ed, doc, 1, 17, 21)),
    ];
    ed.lsp_reply(reply(&first, ReplyBody::Symbols(two)));
    settle(&mut ed);
    type_at(&mut ed, "z", ms(100));
    let (old_jobs, _) = jobs(&mut ed);
    let old = rank_job(&old_jobs[0]).unwrap();
    ed.tick_at(ms(375));
    let call = lsp_calls(&ed.take_requests()).pop().unwrap();
    ed.lsp_reply(reply(&call, ReplyBody::Symbols(Vec::new())));
    // The ranking of the new (empty) set is under way, not answered.
    let (running, _) = jobs(&mut ed);
    assert_eq!(running.len(), 1);
    ed.picker_matched(old);
    // Items appended now wait for the running ranking: no second job.
    let (id, source) = (ed.picker().unwrap().id(), ed.picker().unwrap().source());
    ed.picker_items(id, source, vec![file("/w/x")]);
    let (more, _) = jobs(&mut ed);
    assert!(more.is_empty(), "{} redundant jobs", more.len());
}

// ---- Task 6: global search ----

/// The global searches in `reqs`.
fn searches(reqs: &[Request]) -> Vec<crate::picker::SearchFilesJob> {
    reqs.iter()
        .filter_map(|r| match r {
            Request::PickerSearch(job) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

/// A result at `line` (0-based) of the file `path`, not open.
fn hit(path: &str, line: u32) -> PickerItem {
    PickerItem {
        label: format!("{}:{}", path.trim_start_matches("/w/"), line + 1),
        detail: String::new(),
        target: PickTarget::Place {
            path: PathBuf::from(path),
            open: None,
            range: 0..0,
            line_col: Some(crate::LineCol {
                line: line + 1,
                col: None,
            }),
        },
    }
}

#[test]
fn the_query_reruns_after_requery_delay() {
    let (mut ed, docs, _) = three();
    type_at(&mut ed, "space /", ms(0));
    assert!(
        searches(&settle(&mut ed)).is_empty(),
        "nothing for no query"
    );
    type_at(&mut ed, "t", ms(1_000));
    type_at(&mut ed, "e", ms(1_050));
    assert_eq!(ed.deadline(), Some(ms(1_125)));
    ed.tick_at(ms(1_124));
    assert!(searches(&settle(&mut ed)).is_empty());
    ed.tick_at(ms(1_125));
    let job = searches(&settle(&mut ed)).pop().expect("a search");
    // Smart case: no uppercase letter, any case; anchors at lines.
    assert_eq!(job.matcher.pattern(), "(?mR)(?i)te");
    assert_eq!(job.root, PathBuf::from("/w"));
    // Open documents go with it, to be searched from memory.
    let mut open: Vec<_> = job.open.iter().map(|o| o.doc).collect();
    open.sort();
    let mut want = docs.to_vec();
    want.sort();
    assert_eq!(open, want);
}

#[test]
fn a_stale_search_is_dropped() {
    let (mut ed, _, _) = three();
    type_at(&mut ed, "space /", ms(0));
    type_at(&mut ed, "a", ms(10));
    ed.tick_at(ms(285));
    let a = searches(&settle(&mut ed)).pop().unwrap();
    ed.picker_items(a.picker, a.source, vec![hit("/w/one", 0)]);
    settle(&mut ed);
    assert_eq!(labels(&ed), ["one:1"]);
    // A new query stops the old search at once (not after the debounce).
    type_at(&mut ed, "b", ms(400));
    assert!(a.cancel.load(Ordering::Relaxed));
    ed.tick_at(ms(675));
    let b = searches(&settle(&mut ed)).pop().unwrap();
    assert_ne!(a.source, b.source);
    assert!(labels(&ed).is_empty(), "the old results go");
    ed.picker_items(b.picker, b.source, vec![hit("/w/two", 4)]);
    ed.picker_listed(b.picker, b.source);
    settle(&mut ed);
    assert_eq!(labels(&ed), ["two:5"]);
}

#[test]
fn a_late_batch_from_an_older_query_is_dropped() {
    let (mut ed, _, _) = three();
    type_at(&mut ed, "space /", ms(0));
    type_at(&mut ed, "a", ms(10));
    ed.tick_at(ms(285));
    let a = searches(&settle(&mut ed)).pop().unwrap();
    type_at(&mut ed, "b", ms(400));
    ed.tick_at(ms(675));
    let b = searches(&settle(&mut ed)).pop().unwrap();
    ed.picker_items(a.picker, a.source, vec![hit("/w/late", 0)]);
    ed.picker_listed(a.picker, a.source);
    settle(&mut ed);
    assert!(labels(&ed).is_empty());
    assert!(ed.picker().unwrap().listing(), "b is still searching");
    ed.picker_items(b.picker, b.source, vec![hit("/w/b", 1)]);
    settle(&mut ed);
    assert_eq!(labels(&ed), ["b:2"]);
}

#[test]
fn closing_stops_the_global_search() {
    let (mut ed, _, _) = three();
    type_at(&mut ed, "space /", ms(0));
    type_at(&mut ed, "a", ms(10));
    ed.tick_at(ms(285));
    let job = searches(&settle(&mut ed)).pop().unwrap();
    assert!(!job.cancel.load(Ordering::Relaxed));
    key(&mut ed, "esc");
    assert!(job.cancel.load(Ordering::Relaxed));
    // A debounce still due when the picker closed asks nothing.
    type_at(&mut ed, "space /", ms(300));
    type_at(&mut ed, "x", ms(310));
    key(&mut ed, "esc");
    ed.tick_at(ms(600));
    assert!(searches(&settle(&mut ed)).is_empty());
}

#[test]
fn space_slash_opens_and_selects_the_line() {
    let (mut ed, docs, _) = three();
    type_at(&mut ed, "space /", ms(0));
    type_at(&mut ed, "x", ms(10));
    ed.tick_at(ms(285));
    let job = searches(&settle(&mut ed)).pop().unwrap();
    // A line of an open document, and one of a file not open.
    let text = ed.document(docs[1]).unwrap().text().clone();
    let in_b = PickerItem {
        label: "b.rs:1".into(),
        detail: "b text".into(),
        target: PickTarget::Place {
            path: PathBuf::from("/w/b.rs"),
            open: Some((docs[1], ed.document(docs[1]).unwrap().revision())),
            range: text.line_range_with_terminator(0).unwrap(),
            line_col: None,
        },
    };
    ed.picker_items(job.picker, job.source, vec![in_b, hit("/w/far.rs", 1)]);
    ed.picker_listed(job.picker, job.source);
    settle(&mut ed);
    key(&mut ed, "ret");
    let v = ed.focus().unwrap();
    assert_eq!(ed.view(v).unwrap().doc, docs[1]);
    let s = ed.selection(v).unwrap().primary();
    assert_eq!(
        (s.start(), s.end()),
        (0, 7),
        "the whole line, its break too"
    );
    // The file not open: loaded, then its line selected.
    key(&mut ed, "space '");
    settle(&mut ed);
    key(&mut ed, "down");
    let reqs = key(&mut ed, "ret");
    let target = reqs
        .iter()
        .find_map(|r| match r {
            Request::Open { path, target } if path == Path::new("/w/far.rs") => Some(*target),
            _ => None,
        })
        .expect("an open");
    let far = "zero\none\ntwo\n";
    ed.opened_at(
        PathBuf::from("/w/far.rs"),
        target,
        Ok(crate::file::Loaded {
            text: Text::from(far),
            bom: false,
            lone_crs: 0,
            crs: 0,
            line_ending: crate::LineEnding::Lf,
            disk: crate::file::DiskState {
                size: far.len() as u64,
                modified: None,
                hash: 1,
            },
        }),
    );
    assert!(ed.picker().is_none());
    let v = ed.focus().unwrap();
    let s = ed.selection(v).unwrap().primary();
    assert_eq!((s.start(), s.end()), (5, 9), "`one` and its break");
    key(&mut ed, "v");
    type_at(&mut ed, "space /", ms(5_000));
    assert_eq!(
        ed.picker().unwrap().kind(),
        crate::picker::PickerKind::GlobalSearch
    );
    covers(&ed, &["normal space /", "select space /"]);
}

#[test]
fn a_bad_pattern_says_so_and_opens_nothing() {
    let (mut ed, _, views) = three();
    let view = views[0];
    type_at(&mut ed, "space /", ms(0));
    type_at(&mut ed, "(", ms(10));
    type_at(&mut ed, "ret", ms(20));
    ed.tick_at(ms(285));
    assert!(searches(&settle(&mut ed)).is_empty());
    assert!(ed.message().starts_with("bad pattern"), "{}", ed.message());
    assert!(ed.picker().is_some());
    assert!(!ed.picker().unwrap().listing(), "nothing is coming");
    assert_eq!(ed.focus(), Some(view));
}

#[test]
fn a_cut_search_says_so() {
    let (mut ed, _, _) = three();
    type_at(&mut ed, "space /", ms(0));
    type_at(&mut ed, "a", ms(10));
    ed.tick_at(ms(285));
    let job = searches(&settle(&mut ed)).pop().unwrap();
    assert_eq!(job.limit, crate::picker::PICKER_SEARCH_MAX);
    ed.picker_items(job.picker, job.source, vec![hit("/w/a", 0)]);
    ed.picker_cut(job.picker, job.source);
    assert!(ed.picker().unwrap().cut());
}

#[test]
fn a_reopened_line_result_does_not_take_the_next_line() {
    let (mut ed, docs, views) = three();
    // b.rs holds `needle\nkeep\n`.
    let doc = docs[1];
    ed.set_focus(views[1]).unwrap();
    let len = ed.document(doc).unwrap().text().byte_len();
    ed.commit(
        views[1],
        Transaction::new(
            ChangeSet::from_edits(len, [(0..len, "needle\nkeep\n")]).unwrap(),
            None,
        ),
    )
    .unwrap();
    type_at(&mut ed, "space /", ms(0));
    type_at(&mut ed, "n", ms(10));
    ed.tick_at(ms(285));
    let job = searches(&settle(&mut ed)).pop().unwrap();
    let text = ed.document(doc).unwrap().text().clone();
    let item = PickerItem {
        label: "b.rs:1".into(),
        detail: "needle".into(),
        target: PickTarget::Place {
            path: PathBuf::from("/w/b.rs"),
            open: Some((doc, ed.document(doc).unwrap().revision())),
            range: text.line_range_with_terminator(0).unwrap(),
            line_col: None,
        },
    };
    ed.picker_items(job.picker, job.source, vec![item]);
    ed.picker_listed(job.picker, job.source);
    settle(&mut ed);
    key(&mut ed, "esc");
    // `x` at the start of `keep`: right where the saved range ends.
    ed.commit(
        views[1],
        Transaction::new(ChangeSet::from_edits(12, [(7..7, "x")]).unwrap(), None),
    )
    .unwrap();
    key(&mut ed, "space '");
    settle(&mut ed);
    key(&mut ed, "ret");
    let s = ed.selection(views[1]).unwrap().primary();
    assert_eq!((s.start(), s.end()), (0, 7), "`needle` and its break only");
}

/// Stage 12c final review: accepting a file in a picker while a plugin
/// acts opens nothing (a plugin may not open files).
#[test]
fn a_plugin_cannot_open_a_file_through_the_picker() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(walk.picker, walk.source, vec![file("/w/x.rs")]);
    settle(&mut ed);
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("picker-accept", &Context::default()));
    assert!(
        !settle(&mut ed)
            .iter()
            .any(|r| matches!(r, Request::Open { .. })),
    );
    assert_eq!(ed.message(), "plugin p may not open files");
}

/// Owner review of 12c: an accept a plugin made before the rows came is
/// still the plugin's when the rows arrive.
#[test]
fn a_plugins_deferred_picker_accept_opens_no_file() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("picker-accept", &Context::default()));
    ed.picker_items(walk.picker, walk.source, vec![file("/w/x.rs")]);
    let requests = settle(&mut ed);
    assert!(
        !requests.iter().any(|r| matches!(r, Request::Open { .. })),
        "{requests:?}"
    );
    assert_eq!(ed.message(), "plugin p may not open files");
}

/// Owner review of 12c (C10): an accept a plugin queued on the user's
/// picker goes with the plugin.
#[test]
fn unloading_a_plugin_cancels_the_accept_it_queued() {
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    let p = ed.new_owner("p").unwrap();
    ed.acting_as(p, |ed| ed.run_named("picker-accept", &Context::default()));
    ed.remove_owner(p);
    ed.notify("");
    ed.picker_items(walk.picker, walk.source, vec![file("/w/x.rs")]);
    let requests = settle(&mut ed);
    assert!(!requests.iter().any(|r| matches!(r, Request::Open { .. })));
    assert_eq!(ed.message(), "", "nothing ran for the removed plugin");
    assert!(ed.picker().is_some(), "the user's picker stays open");
}

// ---- Owner review of 12c: what previews keep and show ----

#[test]
fn kept_previews_hold_a_bounded_number_of_bytes() {
    use crate::picker::{PREVIEW_MAX_BYTES, PREVIEWS_KEPT_BYTES, Preview, PreviewDone};
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    let items = (0..6).map(|i| file(&format!("/w/f{i}"))).collect();
    ed.picker_items(walk.picker, walk.source, items);
    settle(&mut ed);
    // Six files of the largest size previewed.
    let big = "x".repeat(PREVIEW_MAX_BYTES as usize);
    for i in 0..6 {
        ed.picker_preview(PreviewDone {
            syntax: None,
            item: None,
            picker: walk.picker,
            path: PathBuf::from(format!("/w/f{i}")),
            preview: Preview::Text(Text::from(big.as_str())),
        });
    }
    let p = ed.picker().unwrap();
    let kept: Vec<usize> = (0..6)
        .filter(|i| p.preview_of(Path::new(&format!("/w/f{i}"))).is_some())
        .collect();
    assert_eq!(kept, [4, 5], "the newest that fit");
    assert!(kept.len() * PREVIEW_MAX_BYTES as usize <= PREVIEWS_KEPT_BYTES);
}

#[test]
fn a_reopened_picker_reads_its_previews_again() {
    use crate::picker::{Preview, PreviewDone};
    let (mut ed, _, _) = three();
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(walk.picker, walk.source, vec![file("/w/f")]);
    settle(&mut ed);
    ed.picker_preview(PreviewDone {
        syntax: None,
        item: None,
        picker: walk.picker,
        path: PathBuf::from("/w/f"),
        preview: Preview::Text(Text::from("old\n")),
    });
    key(&mut ed, "esc");
    // The file may have changed while the picker was closed.
    let reqs = key(&mut ed, "space '");
    assert!(
        reqs.iter()
            .any(|r| matches!(r, Request::PickerPreview(job) if job.path == Path::new("/w/f"))),
        "{reqs:?}"
    );
    assert!(ed.picker().unwrap().preview_of(Path::new("/w/f")).is_none());
}

/// A place in an open document, at its revision now.
fn open_place(ed: &Editor, doc: DocumentId, line: usize) -> PickerItem {
    let d = ed.document(doc).unwrap();
    PickerItem {
        label: format!("line {line}"),
        detail: String::new(),
        target: PickTarget::Place {
            path: d.path().unwrap().to_owned(),
            open: Some((doc, d.revision())),
            range: d.text().line_range_with_terminator(line).unwrap(),
            line_col: None,
        },
    }
}

#[test]
fn the_preview_of_an_open_place_follows_edits_as_accepting_does() {
    let (mut ed, docs, views) = three();
    let doc = docs[0];
    let text = "zero\none\ntwo\n";
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = ChangeSet::from_edits(len, [(0..len, text)]).unwrap();
    ed.commit(views[0], Transaction::new(c, None)).unwrap();
    let item = open_place(&ed, doc, 2);
    ed.open_picker(crate::picker::PickerKind::References, vec![item]);
    settle(&mut ed);
    // Two lines inserted above the result after it was found.
    let c = ChangeSet::from_edits(text.len(), [(0..0, "new\nnew\n")]).unwrap();
    ed.commit(views[0], Transaction::new(c, None)).unwrap();
    let (d, span, view) = ed.picker_preview_place().unwrap();
    assert_eq!((d, view), (doc, Some(views[0])));
    assert!(span.is_empty(), "a place shows its own line");
    let t = ed.document(doc).unwrap().text();
    assert_eq!(t.line_of_offset(span.start).unwrap(), 4, "still `two`");
    // Accepting lands on the same line.
    key(&mut ed, "ret");
    let at = ed.cursor_position(views[0]).unwrap();
    assert_eq!(
        ed.document(doc).unwrap().text().line_of_offset(at).unwrap(),
        4
    );
}

#[test]
fn a_preview_of_an_open_document_asks_for_its_lines_highlighted() {
    use crate::syntax::LanguageInfo;
    let mut ed = Editor::new(100, 30);
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    let text: String = (0..3000).map(|i| format!("let x{i} = {i};\n")).collect();
    let doc = ed.open(Text::from(text.as_str()), Some(PathBuf::from("/w/a.rs")));
    ed.open_view(doc).unwrap();
    ed.take_requests();
    let line_2000 = ed.document(doc).unwrap().text().line_start(2000).unwrap();
    let windows = |reqs: &[Request]| -> Vec<std::ops::Range<usize>> {
        reqs.iter()
            .filter_map(|r| match r {
                Request::Syntax(job) if job.doc == doc => Some(job.windows.clone()),
                _ => None,
            })
            .flatten()
            .collect()
    };
    let item = open_place(&ed, doc, 2000);
    ed.open_picker(crate::picker::PickerKind::References, vec![item]);
    let asked = windows(&settle(&mut ed));
    assert!(
        asked.iter().any(|w| w.contains(&line_2000)),
        "the preview's lines: {asked:?}"
    );
    assert!(
        asked.iter().all(|w| w.len() <= 96 << 10),
        "bounded: {asked:?}"
    );
    // Hidden (C-t), the preview asks for nothing more.
    key(&mut ed, "C-t");
    let c = ChangeSet::from_edits(text.len(), [(0..0, "// x\n")]).unwrap();
    let view = ed.focus().unwrap();
    ed.commit(view, Transaction::new(c, None)).unwrap();
    let asked = windows(&ed.take_requests());
    assert!(!asked.iter().any(|w| w.contains(&line_2000)), "{asked:?}");
}

// ---- Stage 13c-2 D5: a plugin's picker ----

fn plugin_items() -> Vec<PickSpec> {
    ["apple", "banana", "cherry"]
        .iter()
        .map(|t| PickSpec {
            language: None,
            text: (*t).to_owned(),
            detail: String::new(),
            preview: Some(Text::from(format!("about {t}").as_str())),
        })
        .collect()
}

#[test]
fn a_plugin_picker_answers_the_chosen_index_and_previews_its_text() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("x"), None);
    ed.open_view(doc).unwrap();
    let p = ed.new_owner("p").unwrap();
    ed.ask_plugin_pick(p, 7, "Fruit", plugin_items());
    settle(&mut ed);
    assert_eq!(ed.picker_title(), "Fruit");
    assert_eq!(labels(&ed), ["apple", "banana", "cherry"]);
    assert_eq!(
        ed.picker_preview_text().map(|t| t.to_string()).as_deref(),
        Some("about apple")
    );
    typed(&mut ed, "che");
    assert_eq!(current(&ed), "cherry");
    key(&mut ed, "ret");
    assert!(ed.picker().is_none());
    assert_eq!(ed.take_plugin_answers(), [(p, 7, IoAnswer::Pick(Some(2)))]);
    // Not kept for `space '`.
    key(&mut ed, "space '");
    assert!(ed.picker().is_none());
}

#[test]
fn a_plugin_picker_closed_or_replaced_answers_none_once() {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from("x"), None);
    ed.open_view(doc).unwrap();
    let p = ed.new_owner("p").unwrap();
    ed.ask_plugin_pick(p, 1, "A", plugin_items());
    settle(&mut ed);
    key(&mut ed, "esc");
    assert_eq!(ed.take_plugin_answers(), [(p, 1, IoAnswer::Pick(None))]);
    // Replaced by another picker.
    ed.ask_plugin_pick(p, 2, "B", plugin_items());
    settle(&mut ed);
    ed.run_named("picker-buffers", &Context::default());
    assert_eq!(ed.take_plugin_answers(), [(p, 2, IoAnswer::Pick(None))]);
    key(&mut ed, "esc");
    assert!(ed.take_plugin_answers().is_empty());
}

// ---- Stage 13e: highlighted previews ----

fn with_rust(ed: &mut Editor) {
    ed.register_language(
        crate::syntax::LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        crate::editor::Owner::BUILTIN,
    )
    .unwrap();
}

fn preview_jobs(reqs: &[Request]) -> Vec<crate::picker::PreviewJob> {
    reqs.iter()
        .filter_map(|r| match r {
            Request::PickerPreview(job) => Some(job.clone()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_file_preview_is_asked_in_its_language_and_drawn_in_syntax_scopes() {
    use crate::picker::{Preview, PreviewDone, PreviewSyntax};
    use crate::syntax::Span;
    let (mut ed, _, _) = three();
    with_rust(&mut ed);
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(
        walk.picker,
        walk.source,
        vec![file("/w/x.rs"), file("/w/y.txt")],
    );
    let jobs = preview_jobs(&settle(&mut ed));
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    assert_eq!(jobs[0].path, Path::new("/w/x.rs"));
    assert_eq!(jobs[0].language.as_deref(), Some("rust"));
    ed.picker_preview(PreviewDone {
        picker: walk.picker,
        path: PathBuf::from("/w/x.rs"),
        preview: Preview::Text(Text::from("fn a() {}\n")),
        syntax: Some(PreviewSyntax {
            language: "rust".into(),
            captures: std::sync::Arc::from(vec!["keyword".to_owned(), "function".to_owned()]),
            spans: vec![
                Span {
                    start: 0,
                    end: 2,
                    capture: 0,
                },
                Span {
                    start: 3,
                    end: 4,
                    capture: 1,
                },
            ],
        }),
        item: None,
    });
    let p = ed.picker().unwrap();
    let scopes: Vec<(usize, usize, String)> = p
        .preview_spans(Path::new("/w/x.rs"))
        .iter()
        .map(|s| (s.start, s.end, ed.scope_name(s.scope).unwrap().to_owned()))
        .collect();
    assert_eq!(
        scopes,
        [
            (0, 2, "syntax.keyword".to_owned()),
            (3, 4, "syntax.function".to_owned())
        ]
    );
    // A file in no known language is asked with none.
    let jobs = preview_jobs(&key(&mut ed, "C-n"));
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].language, None);
}

#[test]
fn with_syntax_off_previews_are_asked_with_no_language() {
    let (mut ed, _, _) = three();
    with_rust(&mut ed);
    ed.load_config("test", Some("[options]\nsyntax = false\n"));
    let walk = walk_job(&key(&mut ed, "space f"));
    ed.picker_items(walk.picker, walk.source, vec![file("/w/x.rs")]);
    let jobs = preview_jobs(&settle(&mut ed));
    assert_eq!(jobs[0].language, None);
}

#[test]
fn a_plugin_items_preview_is_highlighted_in_the_language_it_names() {
    use crate::picker::{Preview, PreviewDone, PreviewSyntax};
    use crate::syntax::Span;
    let mut ed = Editor::new(80, 24);
    with_rust(&mut ed);
    let doc = ed.open(Text::from("x"), None);
    ed.open_view(doc).unwrap();
    let p = ed.new_owner("p").unwrap();
    let mut items = plugin_items();
    items[0].language = Some("rust".into());
    items[0].preview = Some(Text::from("fn x() {}"));
    ed.ask_plugin_pick(p, 1, "Code", items);
    let jobs = preview_jobs(&settle(&mut ed));
    assert_eq!(jobs.len(), 1, "{jobs:?}");
    let (item, text) = jobs[0].text.clone().unwrap();
    assert_eq!((item, text.to_string()), (0, "fn x() {}".to_owned()));
    assert_eq!(jobs[0].language.as_deref(), Some("rust"));
    ed.picker_preview(PreviewDone {
        picker: jobs[0].picker,
        path: PathBuf::new(),
        preview: Preview::Text(text),
        syntax: Some(PreviewSyntax {
            language: "rust".into(),
            captures: std::sync::Arc::from(vec!["keyword".to_owned()]),
            spans: vec![Span {
                start: 0,
                end: 2,
                capture: 0,
            }],
        }),
        item: Some(0),
    });
    let spans = ed.picker_preview_text_spans();
    assert_eq!(spans.len(), 1);
    assert_eq!(ed.scope_name(spans[0].scope), Some("syntax.keyword"));
    // Asked once; an item naming no language is never asked.
    assert!(preview_jobs(&settle(&mut ed)).is_empty());
    let jobs = preview_jobs(&key(&mut ed, "C-n"));
    assert!(jobs.is_empty(), "{jobs:?}");
    assert!(ed.picker_preview_text_spans().is_empty());
}

/// Hints follow the keymap: the default key, nothing for an unknown
/// command, and nothing once the user binds that key to another command.
#[test]
fn key_for_follows_the_keymap() {
    let mut ed = Editor::new(80, 24);
    assert_eq!(
        ed.key_for(ModeId::PICKER, "picker-toggle-preview")
            .as_deref(),
        Some("C-t")
    );
    assert_eq!(ed.key_for(ModeId::PICKER, "no-such-command"), None);
    ed.load_config("test", Some("[keys.picker]\n\"C-t\" = \"picker-close\"\n"));
    assert_eq!(ed.config_errors(), []);
    assert_eq!(ed.key_for(ModeId::PICKER, "picker-toggle-preview"), None);
}

/// ADR-018: `A-e` turns a search's rows into excerpts of one editable
/// multibuffer; a file not open joins once loaded in the background.
#[test]
fn alt_e_opens_the_rows_in_a_multibuffer() {
    let (mut ed, docs, _) = three();
    type_at(&mut ed, "space /", ms(0));
    type_at(&mut ed, "x", ms(10));
    ed.tick_at(ms(285));
    let job = searches(&settle(&mut ed)).pop().unwrap();
    let text = ed.document(docs[1]).unwrap().text().clone();
    let in_b = PickerItem {
        label: "b.rs:1".into(),
        detail: "b text".into(),
        target: PickTarget::Place {
            path: PathBuf::from("/w/b.rs"),
            open: Some((docs[1], ed.document(docs[1]).unwrap().revision())),
            range: text.line_range_with_terminator(0).unwrap(),
            line_col: None,
        },
    };
    ed.picker_items(job.picker, job.source, vec![in_b, hit("/w/far.rs", 1)]);
    ed.picker_listed(job.picker, job.source);
    settle(&mut ed);
    let reqs = key(&mut ed, "A-e");
    assert!(ed.picker().is_none());
    let v = ed.focus().unwrap();
    let m = ed.view(v).unwrap().doc;
    assert!(ed.multibuffer_of(m).is_some());
    assert_eq!(ed.document(m).unwrap().text().to_string(), "b text\n");
    let target = reqs
        .iter()
        .find_map(|r| match r {
            Request::Open { path, target } if path == Path::new("/w/far.rs") => Some(*target),
            _ => None,
        })
        .expect("a background load");
    assert_eq!(target.place, Place::Background);
    let far = "zero\none\ntwo\n";
    ed.opened_at(
        PathBuf::from("/w/far.rs"),
        target,
        Ok(crate::file::Loaded {
            text: Text::from(far),
            bom: false,
            lone_crs: 0,
            crs: 0,
            line_ending: crate::LineEnding::Lf,
            disk: crate::file::DiskState {
                size: far.len() as u64,
                modified: None,
                hash: 1,
            },
        }),
    );
    ed.flush_events();
    assert_eq!(ed.focus(), Some(v), "the load shows nothing");
    assert_eq!(
        ed.document(m).unwrap().text().to_string(),
        "b text\nzero\none\ntwo\n",
        "line 1 and a line of context around it"
    );
}
