//! Stage 9: syntax jobs, results, the span cache, and scope styles
//! through the editor.

use std::sync::Arc;

use super::*;
use crate::syntax::{Edits, LanguageInfo, Span, SyntaxDone, SyntaxJob, SyntaxSpan};
use crate::theme::Attributes;
use crate::{ChangeSet, Transaction};

fn key(c: char) -> Event {
    Event::Key(KeyEvent::plain(KeyCode::Char(c)))
}

fn rust_editor(text: &str) -> (Editor, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    ed.register_language(
        LanguageInfo {
            name: "rust".into(),
            extensions: vec!["rs".into()],
            first_lines: vec![],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    let doc = ed.open(Text::from(text), Some("main.rs".into()));
    let view = ed.open_view(doc).unwrap();
    (ed, doc, view)
}

fn lines(n: usize) -> String {
    (0..n).map(|i| format!("let x{i} = {i};\n")).collect()
}

fn jobs(ed: &mut Editor) -> Vec<SyntaxJob> {
    ed.take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Syntax(job) => Some(job),
            _ => None,
        })
        .collect()
}

fn one_job(ed: &mut Editor) -> SyntaxJob {
    let mut all = jobs(ed);
    assert_eq!(all.len(), 1, "{all:?}");
    all.pop().unwrap()
}

/// The worker's answer to `job`: `spans` with capture 0 = `keyword`.
fn done(job: &SyntaxJob, spans: &[(usize, usize)]) -> SyntaxDone {
    SyntaxDone {
        doc: job.doc,
        job: job.job,
        revision: job.revision,
        language: job.language.clone(),
        windows: job.windows.clone(),
        spans: spans
            .iter()
            .map(|&(start, end)| Span {
                start,
                end,
                capture: 0,
            })
            .collect(),
        captures: Arc::from(vec!["keyword".to_owned()]),
        error: None,
        objects: None,
    }
}

fn spans(ed: &Editor, doc: DocumentId, range: std::ops::Range<usize>) -> Vec<(usize, usize)> {
    ed.document(doc)
        .unwrap()
        .syntax_spans(range)
        .iter()
        .map(|s| (s.start, s.end))
        .collect()
}

fn type_at_start(ed: &mut Editor, view: ViewId, s: &str) {
    ed.handle(&key('i'));
    ed.set_selection(view, Selection::point(0)).unwrap();
    for c in s.chars() {
        ed.handle(&key(c));
    }
}

#[test]
fn opening_a_highlighted_document_requests_its_visible_windows() {
    let text = lines(200);
    let (mut ed, doc, view) = rust_editor(&text);
    let height = ed.tiles()[0].1.height as usize;
    let job = one_job(&mut ed);
    assert_eq!(job.doc, doc);
    assert_eq!(&*job.language, "rust");
    assert_eq!(job.edits, Edits::Reset);
    assert_eq!(job.revision, ed.document(doc).unwrap().revision());
    let t = Text::from(text.as_str());
    let end = t.line_range_with_terminator(2 * height).unwrap().end;
    assert_eq!(job.windows.len(), 1);
    assert_eq!(job.windows[0], 0..end);
    assert_eq!(job.text.to_string(), text);
    let _ = view;
}

#[test]
fn unchanged_state_requests_nothing() {
    let (mut ed, _, _) = rust_editor(&lines(50));
    one_job(&mut ed);
    assert!(jobs(&mut ed).is_empty());
    // A motion inside the requested windows asks for nothing either.
    ed.handle(&key('j'));
    assert!(jobs(&mut ed).is_empty());
}

#[test]
fn typing_requests_incremental_edits() {
    let (mut ed, _, view) = rust_editor(&lines(50));
    let first = one_job(&mut ed);
    type_at_start(&mut ed, view, "x");
    let job = one_job(&mut ed);
    match &job.edits {
        Edits::Incremental { base, edits } => {
            assert_eq!(*base, first.revision);
            assert_eq!(edits.len(), 1);
            assert_eq!((edits[0].start_byte, edits[0].new_end_byte), (0, 1));
        }
        Edits::Reset => panic!("expected incremental edits"),
    }
}

/// DECISIONS 117: keys taken one at a time without syntax jobs, then once
/// with them, build one job whose edits cover every key.
#[test]
fn a_burst_taken_without_syntax_builds_one_job_for_all_its_keys() {
    let (mut ed, _, view) = rust_editor(&lines(50));
    let first = one_job(&mut ed);
    ed.handle(&key('i'));
    ed.set_selection(view, Selection::point(0)).unwrap();
    for c in "abc".chars() {
        ed.handle(&key(c));
        let taken = ed.take_requests_except_syntax();
        assert!(
            !taken.iter().any(|r| matches!(r, Request::Syntax(_))),
            "{taken:?}"
        );
    }
    let job = one_job(&mut ed);
    match &job.edits {
        Edits::Incremental { base, edits } => {
            assert_eq!(*base, first.revision);
            let inserted: usize = edits.iter().map(|e| e.new_end_byte - e.start_byte).sum();
            assert_eq!(inserted, 3, "{edits:?}");
        }
        Edits::Reset => panic!("expected incremental edits"),
    }
    assert_eq!(job.text.to_string(), format!("abc{}", lines(50)));
}

#[test]
fn results_are_installed_and_drawn_spans_follow_edits() {
    let (mut ed, doc, view) = rust_editor("let a = 1;\n");
    let job = one_job(&mut ed);
    let fx = ed.syntax_done(done(&job, &[(0, 3), (8, 9)]));
    assert!(fx.syntax && fx.needs_redraw());
    assert_eq!(spans(&ed, doc, 0..20), [(0, 3), (8, 9)]);
    let scope = ed.document(doc).unwrap().syntax_spans(0..3)[0].scope;
    assert_eq!(ed.scope_name(scope), Some("syntax.keyword"));
    assert_eq!(spans(&ed, doc, 4..8), [] as [(usize, usize); 0]);
    // Typing at the start shifts them (provisional until the next result).
    type_at_start(&mut ed, view, "x");
    assert_eq!(spans(&ed, doc, 0..20), [(1, 4), (9, 10)]);
    // Typing inside the keyword keeps it around the insertion.
    ed.set_selection(view, Selection::point(2)).unwrap();
    ed.handle(&key('y'));
    assert_eq!(spans(&ed, doc, 0..20), [(1, 5), (10, 11)]);
}

#[test]
fn older_results_are_dropped() {
    let (mut ed, doc, view) = rust_editor("let a = 1;\n");
    let old = one_job(&mut ed);
    type_at_start(&mut ed, view, "x");
    let new = one_job(&mut ed);
    assert!(ed.syntax_done(done(&new, &[(1, 4)])).syntax);
    // The older result arrives late: dropped.
    assert!(!ed.syntax_done(done(&old, &[(0, 1)])).syntax);
    assert_eq!(spans(&ed, doc, 0..20), [(1, 4)]);
    // So is a repeat of the installed one.
    assert!(!ed.syntax_done(done(&new, &[(0, 1)])).syntax);
}

#[test]
fn results_mapped_forward_through_the_log() {
    let (mut ed, doc, view) = rust_editor("let a = 1;\n");
    let job = one_job(&mut ed);
    type_at_start(&mut ed, view, "abc");
    assert!(ed.syntax_done(done(&job, &[(0, 3), (8, 9)])).syntax);
    assert_eq!(spans(&ed, doc, 0..20), [(3, 6), (11, 12)]);
}

#[test]
fn results_past_the_log_are_dropped() {
    let (mut ed, _, _) = rust_editor("");
    // A document whose log keeps only the last change.
    let short = crate::document::RevisionLog::with_limits(std::num::NonZeroUsize::MIN, 1 << 20);
    let document = Document::new(Text::from("let a = 1;\n"), Some("b.rs".into())).with_log(short);
    let view = ed.open_document(document);
    let doc = ed.view(view).unwrap().doc();
    let job = jobs(&mut ed).into_iter().find(|j| j.doc == doc).unwrap();
    type_at_start(&mut ed, view, "xyz");
    assert!(!ed.syntax_done(done(&job, &[(0, 3)])).syntax);
    assert_eq!(spans(&ed, doc, 0..20), [] as [(usize, usize); 0]);
}

#[test]
fn results_for_another_language_are_dropped() {
    let (mut ed, doc, _) = rust_editor("let a = 1;\n");
    let job = one_job(&mut ed);
    ed.register_language(
        LanguageInfo {
            name: "toml".into(),
            extensions: vec!["toml".into()],
            first_lines: vec![],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    ed.set_language(doc, Some("toml")).unwrap();
    assert!(!ed.syntax_done(done(&job, &[(0, 3)])).syntax);
    ed.set_language(doc, None).unwrap();
    assert!(!ed.syntax_done(done(&job, &[(0, 3)])).syntax);
    // Switching language tells the worker to forget the old tree.
    assert!(
        ed.take_requests()
            .iter()
            .any(|r| matches!(r, Request::SyntaxClose(d) if *d == doc))
    );
}

#[test]
fn results_for_closed_documents_are_dropped() {
    let (mut ed, doc, _) = rust_editor("let a = 1;\n");
    let job = one_job(&mut ed);
    ed.close_document(doc).unwrap();
    assert!(!ed.syntax_done(done(&job, &[(0, 3)])).syntax);
}

#[test]
fn closing_a_document_requests_close() {
    let (mut ed, doc, _) = rust_editor("let a = 1;\n");
    one_job(&mut ed);
    ed.close_document(doc).unwrap();
    let requests = ed.take_requests();
    assert!(
        requests
            .iter()
            .any(|r| matches!(r, Request::SyntaxClose(d) if *d == doc)),
        "{requests:?}"
    );
}

#[test]
fn windows_are_clamped_on_long_lines() {
    let line = "x".repeat(1 << 20);
    let (mut ed, _, view) = rust_editor(&line);
    let job = one_job(&mut ed);
    assert!(
        job.windows.iter().all(|w| w.len() <= 96 << 10),
        "{:?}",
        job.windows
    );
    assert!(job.windows[0].contains(&0));
    // Scrolled to the middle: the window follows the visible bytes.
    ed.set_selection(view, Selection::point(500_000)).unwrap();
    let job = one_job(&mut ed);
    let w = &job.windows[0];
    assert!(w.len() <= 96 << 10, "{w:?}");
    assert!(w.contains(&499_990), "{w:?}");
}

#[test]
fn scope_styles_fall_back_by_prefix() {
    let (mut ed, _, _) = rust_editor("");
    ed.load_config("test", Some("[theme]\n\"syntax.function\" = \"bold\"\n"));
    assert_eq!(ed.config_errors(), []);
    let method = ed.scope("syntax.function.method");
    let keyword = ed.scope("syntax.keyword.unknown");
    assert!(ed.scope_style(method).attributes.contains(Attributes::BOLD));
    assert_eq!(
        ed.scope_style(keyword),
        ed.theme().get("syntax.keyword").unwrap_or_default()
    );
    // A reload restyles at once.
    ed.load_config("test", Some("[theme]\n\"syntax.function\" = \"italic\"\n"));
    assert!(
        ed.scope_style(method)
            .attributes
            .contains(Attributes::ITALIC)
    );
    assert!(!ed.scope_style(method).attributes.contains(Attributes::BOLD));
}

#[test]
fn syntax_off_requests_nothing() {
    let (mut ed, _, _) = rust_editor(&lines(5));
    ed.set_option(Scope::Global, OptionId::SYNTAX, OptionValue::Bool(false))
        .unwrap();
    assert!(jobs(&mut ed).is_empty());
}

#[test]
fn spans_in_a_range_are_the_overlapping_ones() {
    let (mut ed, doc, _) = rust_editor("let a = 1;\nlet b = 2;\n");
    let job = one_job(&mut ed);
    ed.syntax_done(done(&job, &[(0, 3), (8, 9), (11, 14), (19, 20)]));
    assert_eq!(spans(&ed, doc, 2..12), [(0, 3), (8, 9), (11, 14)]);
    assert_eq!(spans(&ed, doc, 3..8), [] as [(usize, usize); 0]);
    assert_eq!(spans(&ed, doc, 20..22), [] as [(usize, usize); 0]);
    let _: &[SyntaxSpan] = ed.document(doc).unwrap().syntax_spans(0..0);
}

/// A document over `syntax-max-bytes` is not parsed (its tree would be
/// about 35 bytes per byte of text: DECISIONS 059); one that grows past
/// it stops being parsed and the worker forgets its tree. Either way it
/// keeps its language (owner decision 2026-11-18: LSP keys on it).
#[test]
fn documents_over_the_size_cap_are_not_parsed() {
    let (mut ed, _, _) = rust_editor("");
    ed.load_config("test", Some("[options]\n\"syntax-max-bytes\" = 100\n"));
    assert_eq!(ed.config_errors(), []);
    let big = ed.open(Text::from("x".repeat(200).as_str()), Some("big.rs".into()));
    assert_eq!(ed.language_name(big), Some("rust"));
    assert!(!ed.document(big).unwrap().is_highlighted());
    let small = ed.open(Text::from("fn a() {}\n"), Some("small.rs".into()));
    assert_eq!(ed.language_name(small), Some("rust"));
    let view = ed.open_view(small).unwrap();
    ed.take_requests();
    // Grows past the cap.
    let len = ed.document(small).unwrap().text().byte_len();
    let c = ChangeSet::from_edits(len, [(0..0, "y".repeat(100))]).unwrap();
    ed.commit(view, Transaction::new(c, None)).unwrap();
    let requests = ed.take_requests();
    assert!(
        requests
            .iter()
            .any(|r| matches!(r, Request::SyntaxClose(d) if *d == small)),
        "{requests:?}"
    );
    assert!(!requests.iter().any(|r| matches!(r, Request::Syntax(_))));
    assert!(!ed.document(small).unwrap().is_highlighted());
    assert_eq!(ed.language_name(small), Some("rust"));
    // The default cap is 8 MiB.
    assert_eq!(
        Editor::new(10, 10).option(OptionId::SYNTAX_MAX_BYTES, None),
        Some(OptionValue::Int(8 << 20))
    );
}

/// Owner report 2026-11-18 (1): after the first highlights, scrolling
/// well past them without editing asks for the new window, and its
/// result (same revision) is installed.
#[test]
fn scrolling_past_the_highlights_installs_the_new_window() {
    let text = lines(500);
    let (mut ed, doc, view) = rust_editor(&text);
    let first = one_job(&mut ed);
    assert!(ed.syntax_done(done(&first, &[(0, 3)])).syntax);
    let far = Text::from(text.as_str()).line_start(300).unwrap();
    ed.set_selection(view, Selection::point(far)).unwrap();
    let second = one_job(&mut ed);
    assert_eq!(second.revision, first.revision, "no edit");
    assert!(second.windows.iter().any(|w| w.contains(&far)));
    let fx = ed.syntax_done(done(&second, &[(far, far + 3)]));
    assert!(fx.syntax, "the new window's result is installed");
    assert_eq!(spans(&ed, doc, far..far + 10), [(far, far + 3)]);
    // The first result arriving again is still dropped.
    assert!(!ed.syntax_done(done(&first, &[(0, 3)])).syntax);
}

/// Owner report 2026-11-18 (2): growing past `syntax-max-bytes` turns
/// highlighting off without forgetting the language; undoing back under
/// the cap turns it on again (a fresh parse).
#[test]
fn highlighting_returns_when_undo_brings_a_file_under_the_cap() {
    let (mut ed, _, _) = rust_editor("");
    ed.load_config("test", Some("[options]\n\"syntax-max-bytes\" = 100\n"));
    let doc = ed.open(Text::from("fn a() {}\n"), Some("small.rs".into()));
    let view = ed.open_view(doc).unwrap();
    ed.take_requests();
    let c = ChangeSet::from_edits(10, [(0..0, "y".repeat(100))]).unwrap();
    ed.commit(view, Transaction::new(c, None)).unwrap();
    let requests = ed.take_requests();
    assert!(
        requests
            .iter()
            .any(|r| matches!(r, Request::SyntaxClose(d) if *d == doc))
    );
    assert!(!ed.document(doc).unwrap().is_highlighted());
    assert_eq!(ed.language_name(doc), Some("rust"), "the language stays");
    ed.command_line("undo");
    assert_eq!(ed.document(doc).unwrap().text().byte_len(), 10);
    let job = jobs(&mut ed).into_iter().find(|j| j.doc == doc);
    assert!(
        matches!(&job, Some(j) if j.edits == Edits::Reset),
        "highlighting resumes with a fresh parse: {job:?}"
    );
    assert!(ed.document(doc).unwrap().is_highlighted());
}

/// Owner report 2026-11-18 (3): a result for a job made before the
/// `syntax` option was turned off and on again belongs to the old
/// highlighting session and is dropped, even at the same revision.
#[test]
fn a_result_from_before_syntax_off_and_on_is_dropped() {
    let (mut ed, doc, _) = rust_editor("let a = 1;\n");
    let old = one_job(&mut ed);
    ed.set_option(Scope::Global, OptionId::SYNTAX, OptionValue::Bool(false))
        .unwrap();
    ed.set_option(Scope::Global, OptionId::SYNTAX, OptionValue::Bool(true))
        .unwrap();
    let new = one_job(&mut ed);
    assert_eq!(new.edits, Edits::Reset);
    assert_eq!(old.revision, new.revision);
    assert!(!ed.syntax_done(done(&old, &[(0, 3)])).syntax, "old session");
    assert_eq!(spans(&ed, doc, 0..20), [] as [(usize, usize); 0]);
    assert!(ed.syntax_done(done(&new, &[(0, 3)])).syntax);
}

/// Owner report 2026-11-18 (4): with wrapping off, a 100 KB first line
/// does not use up the request so the short visible lines below it go
/// unrequested.
#[test]
fn lines_after_a_long_line_are_requested() {
    let text = format!("{}\nfn b() {{}}\nfn c() {{}}\n", "x".repeat(100_000));
    let (mut ed, _, _) = rust_editor(&text);
    let job = one_job(&mut ed);
    for line_start in [100_001, 100_011] {
        assert!(
            job.windows
                .iter()
                .any(|w| w.start <= line_start && line_start + 9 <= w.end),
            "line at {line_start} not requested: {:?}",
            job.windows
        );
    }
    let total: usize = job.windows.iter().map(|w| w.len()).sum();
    assert!(total <= 96 << 10, "{total} bytes requested");
}

/// Owner review 5: on a long soft-wrapped line of emoji (25 bytes for two
/// columns), the request stopped at byte 7,360 while the last visible
/// row started at 9,670: it guessed four bytes a column. It now asks for
/// the rows the view shows.
#[test]
fn review_every_visible_wrapped_row_is_requested() {
    let family = "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}\u{200d}\u{1f466}";
    let text = format!("\"{}\"\n", family.repeat(5_000));
    let (mut ed, doc, view) = rust_editor(&text);
    ed.command_line("set soft-wrap true");
    let mut asked = jobs(&mut ed);
    let job = asked.pop().expect("a job after wrapping");
    let rows = usize::from(ed.tiles().iter().find(|t| t.0 == view).unwrap().1.height);
    let document = ed.document(doc).unwrap();
    let last_row = ed
        .view(view)
        .unwrap()
        .layout()
        .rows(document, 0, 0)
        .nth(rows - 1)
        .expect("the line fills the screen");
    assert!(
        last_row.start > 8_000,
        "a screen of emoji: {}",
        last_row.start
    );
    assert!(
        job.windows
            .iter()
            .any(|w| w.start <= last_row.start && last_row.end <= w.end),
        "the last visible row {}..{} is in no window: {:?}",
        last_row.start,
        last_row.end,
        job.windows
    );
}

/// An empty document is still parsed (its window is empty, not absent).
#[test]
fn an_empty_document_gets_a_job() {
    let (mut ed, doc, _) = rust_editor("");
    let job = one_job(&mut ed);
    assert_eq!(job.doc, doc);
    assert_eq!(job.windows.first(), Some(&(0..0)));
    assert_eq!(job.windows.len(), 1);
}

// ---- Stage 9 independent review (2026-11-18): its failing tests ----

/// Scrolling without editing asks for new windows at the same revision;
/// the worker's answer must be installed, or the newly visible lines stay
/// unhighlighted until the next edit.
#[test]
fn review_result_for_scrolled_windows_at_the_same_revision_is_installed() {
    let text = lines(2000);
    let (mut ed, doc, view) = rust_editor(&text);
    let first = one_job(&mut ed);
    assert!(ed.syntax_done(done(&first, &[(0, 3)])).syntax);
    // Scroll far down: a new job, same revision, other windows.
    let t = Text::from(text.as_str());
    let far = t.line_start(1500).unwrap();
    ed.set_selection(view, Selection::point(far)).unwrap();
    let second = one_job(&mut ed);
    assert_eq!(second.revision, first.revision);
    assert!(second.windows[0].contains(&far), "{:?}", second.windows);
    let fx = ed.syntax_done(done(&second, &[(far, far + 3)]));
    assert!(
        fx.syntax,
        "the result for the scrolled-to windows (same revision {:?}, windows {:?}) was dropped",
        second.revision, second.windows
    );
    assert_eq!(spans(&ed, doc, far..far + 10), [(far, far + 3)]);
}

/// Owner syntax review: scroll from A to B and back to A. B's result,
/// arriving after the scroll back, replaced the whole cache and blanked
/// A's valid colors until A's own result came. A result replaces spans in
/// its windows only.
#[test]
fn review_a_result_for_other_windows_keeps_the_spans_outside_them() {
    let text = lines(2000);
    let (mut ed, doc, view) = rust_editor(&text);
    let first = one_job(&mut ed);
    assert!(ed.syntax_done(done(&first, &[(0, 3)])).syntax);
    let t = Text::from(text.as_str());
    let far = t.line_start(1500).unwrap();
    ed.set_selection(view, Selection::point(far)).unwrap();
    let b = one_job(&mut ed);
    ed.set_selection(view, Selection::point(0)).unwrap();
    let back = one_job(&mut ed);
    assert!(ed.syntax_done(done(&b, &[(far, far + 3)])).syntax);
    assert_eq!(spans(&ed, doc, 0..10), [(0, 3)], "A keeps its colors");
    assert_eq!(spans(&ed, doc, far..far + 10), [(far, far + 3)]);
    // A's own result replaces A's spans, and keeps B's.
    assert!(ed.syntax_done(done(&back, &[(4, 5)])).syntax);
    assert_eq!(spans(&ed, doc, 0..10), [(4, 5)]);
    assert_eq!(spans(&ed, doc, far..far + 10), [(far, far + 3)]);
}

/// Owner syntax review: installing 8,750 spans across 500 revisions took
/// about 11 ms on the editor thread (52 µs for a current result). A
/// result whose mapping would cost more than the budget is skipped: a
/// newer job is already queued, and the provisional spans stay.
#[test]
fn review_a_result_too_costly_to_map_is_skipped() {
    let (mut ed, doc, view) = rust_editor(&lines(2000));
    let job = one_job(&mut ed);
    let window = job.windows[0].clone();
    let many: Vec<(usize, usize)> = (window.start..window.end).map(|i| (i, i + 1)).collect();
    // 1,000 revisions behind (within the log's 1,024), well over budget.
    assert!(many.len() * 1000 > 2 << 18, "{}", many.len());
    let insert = |ed: &mut Editor| {
        let len = ed.document(doc).unwrap().text().byte_len();
        let changes = ChangeSet::from_edits(len, [(len..len, "x")]).unwrap();
        ed.commit(view, Transaction::new(changes, None)).unwrap();
    };
    for _ in 0..1000 {
        insert(&mut ed);
    }
    ed.take_requests();
    let fx = ed.syntax_done(done(&job, &many));
    assert!(!fx.syntax, "skipped");
    assert!(spans(&ed, doc, window.clone()).is_empty());
    // A few revisions behind, the same result is mapped and installed.
    let (mut ed, doc, view) = rust_editor(&lines(2000));
    let job = one_job(&mut ed);
    let insert = |ed: &mut Editor| {
        let len = ed.document(doc).unwrap().text().byte_len();
        let changes = ChangeSet::from_edits(len, [(len..len, "x")]).unwrap();
        ed.commit(view, Transaction::new(changes, None)).unwrap();
    };
    for _ in 0..3 {
        insert(&mut ed);
    }
    assert!(ed.syntax_done(done(&job, &many)).syntax);
    assert_eq!(spans(&ed, doc, window).len(), many.len());
}

/// A second view of the document (a split) asks for its windows at the
/// same revision; its result must be installed.
#[test]
fn review_result_for_a_split_view_at_the_same_revision_is_installed() {
    let text = lines(2000);
    let (mut ed, doc, _view) = rust_editor(&text);
    let first = one_job(&mut ed);
    assert!(ed.syntax_done(done(&first, &[(0, 3)])).syntax);
    let t = Text::from(text.as_str());
    let far = t.line_start(1500).unwrap();
    let second_view = ed.open_view(doc).unwrap();
    ed.set_selection(second_view, Selection::point(far))
        .unwrap();
    let second = one_job(&mut ed);
    assert_eq!(second.revision, first.revision);
    let fx = ed.syntax_done(done(&second, &[(0, 3), (far, far + 3)]));
    assert!(
        fx.syntax,
        "split view's result at the same revision was dropped"
    );
    assert_eq!(spans(&ed, doc, far..far + 10), [(far, far + 3)]);
}

/// A line longer than the window clamp at the top of the view: the lines
/// drawn below it on the same screen are never requested.
#[test]
fn review_lines_below_a_long_top_line_are_requested() {
    let text = format!("//{}\nfn main() {{}}\n", "x".repeat(200_000));
    let (mut ed, _, _) = rust_editor(&text);
    let job = one_job(&mut ed);
    let second_line = 200_003;
    assert!(
        job.windows.iter().any(|w| w.contains(&second_line)),
        "visible line 1 (byte {second_line}) is in no window: {:?}",
        job.windows
    );
}

/// The same with horizontal scrolling: a short top line, then a long line
/// scrolled far to the right.
#[test]
fn review_horizontally_scrolled_long_line_below_the_top_is_requested() {
    let text = format!("fn a() {{}}\n{}\n", "x".repeat(300_000));
    let (mut ed, _, view) = rust_editor(&text);
    one_job(&mut ed);
    // The cursor far into line 1 scrolls the view right; line 0 stays on top.
    let target = 11 + 250_000;
    ed.set_selection(view, Selection::point(target)).unwrap();
    assert_eq!(ed.view(view).unwrap().top(), 0);
    assert!(ed.view(view).unwrap().left() > 200_000);
    let asked = jobs(&mut ed);
    assert!(
        asked
            .iter()
            .any(|j| j.windows.iter().any(|w| w.contains(&target))),
        "visible byte {target} of line 1 is in no requested window: {:?}",
        asked.iter().map(|j| &j.windows).collect::<Vec<_>>()
    );
}

/// A document that grew past `syntax-max-bytes` and shrank back is
/// parsed again (only an unrelated option change brings it back today).
#[test]
fn review_document_shrinking_below_the_cap_is_parsed_again() {
    let (mut ed, doc, view) = rust_editor("fn a() {}\n");
    ed.load_config("test", Some("[options]\n\"syntax-max-bytes\" = 100\n"));
    ed.take_requests();
    let len = ed.document(doc).unwrap().text().byte_len();
    let grow = ChangeSet::from_edits(len, [(0..0, "y".repeat(100))]).unwrap();
    ed.commit(view, Transaction::new(grow, None)).unwrap();
    ed.take_requests();
    // Adapted (owner decision 2026-11-18): the language stays; only the
    // highlighting stops.
    assert!(!ed.document(doc).unwrap().is_highlighted());
    let len = ed.document(doc).unwrap().text().byte_len();
    let shrink = ChangeSet::from_edits(len, [(0..100, "")]).unwrap();
    ed.commit(view, Transaction::new(shrink, None)).unwrap();
    let requests = ed.take_requests();
    assert!(
        ed.document(doc).unwrap().is_highlighted()
            && requests
                .iter()
                .any(|r| matches!(r, Request::Syntax(j) if j.doc == doc)),
        "back under the cap, still not parsed; requests {requests:?}"
    );
}

/// Stage 10b (C), recorded as not a bug: two views of one long line, the
/// second scrolled far right. Typing in the first, inside the line's
/// prefix (which drops the second view's later layout marks), still asks
/// for the bytes the second view shows, not the line's start: after the
/// edit, `sync_visible` (Stage 7c review R2) brings every view on screen
/// up to date before the windows are worked out.
#[test]
fn a_second_view_far_along_a_long_line_keeps_its_window() {
    let line = "x".repeat(300_000) + "\n";
    let (mut ed, _, a) = rust_editor(&line);
    jobs(&mut ed);
    ed.command_line("vsplit");
    let b = ed.focus().unwrap();
    assert_ne!(a, b);
    ed.set_selection(b, Selection::point(200_000)).unwrap();
    jobs(&mut ed);
    assert!(ed.view(b).unwrap().left() > 190_000, "b scrolled right");
    ed.set_focus(a).unwrap();
    // Inside the line's prefix, before b's marks: they depend on it.
    ed.handle(&key('i'));
    ed.set_selection(a, Selection::point(10)).unwrap();
    ed.handle(&key('y'));
    let windows: Vec<_> = jobs(&mut ed).into_iter().flat_map(|j| j.windows).collect();
    assert!(
        windows.iter().any(|w| w.contains(&200_001)),
        "b's visible bytes asked for: {windows:?}"
    );
}

/// Stage 10b owner review (P2): which bytes of a long unwrapped line
/// are on screen depends on the tab width (the byte at display column
/// `left`), so changing it asks for the bytes now shown even though
/// nothing scrolled.
#[test]
fn a_tab_width_change_asks_for_the_bytes_now_shown() {
    // A line of tabs above a plain one holding the cursor far right: the
    // plain line decides the horizontal scroll, whatever the tab width.
    let text = "\t".repeat(60_000) + "\n" + &"x".repeat(120_000) + "\n";
    let (mut ed, _, view) = rust_editor(&text);
    ed.command_line("set tab-width 4");
    ed.set_selection(view, Selection::point(60_001 + 100_000))
        .unwrap();
    jobs(&mut ed);
    let left = ed.view(view).unwrap().left();
    assert!(left > 90_000, "{left}");
    ed.command_line("set tab-width 8");
    assert_eq!(ed.view(view).unwrap().left(), left, "nothing scrolled");
    // Column `left` of the tab line is now at byte left / 8, not left / 4.
    let shown = left / 8;
    let windows: Vec<_> = jobs(&mut ed).into_iter().flat_map(|j| j.windows).collect();
    assert!(
        windows.iter().any(|w| w.contains(&shown)),
        "byte {shown} asked for: {windows:?}"
    );
}

/// Stage 10b (C): typing a first line that names a language (a shebang)
/// detects it at once, and deleting it undetects it, in a document with
/// no extension to go by. An unrelated `:set` does not change anything:
/// detection follows the text, not option changes.
#[test]
fn typing_a_shebang_detects_the_language() {
    let mut ed = Editor::new(80, 24);
    ed.register_language(
        LanguageInfo {
            name: "python".into(),
            extensions: vec!["py".into()],
            first_lines: vec!["#!/usr/bin/env python".into()],
        },
        Owner::BUILTIN,
    )
    .unwrap();
    let doc = ed.open(Text::from("print(1)\n"), None);
    let view = ed.open_view(doc).unwrap();
    assert_eq!(ed.language_name(doc), None);
    ed.handle(&key('i'));
    ed.set_selection(view, Selection::point(0)).unwrap();
    for c in "#!/usr/bin/env python\n".chars() {
        let event = if c == '\n' {
            Event::Key(KeyEvent::plain(KeyCode::Enter))
        } else {
            key(c)
        };
        ed.handle(&event);
    }
    assert_eq!(ed.language_name(doc), Some("python"), "detected as typed");
    ed.command_line("set tab-width 2");
    assert_eq!(ed.language_name(doc), Some("python"));
    // Undo it all: the shebang is gone, and so is the language.
    for _ in 0..30 {
        ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Esc)));
        ed.handle(&key('u'));
    }
    assert_eq!(ed.document(doc).unwrap().text().to_string(), "print(1)\n");
    assert_eq!(ed.language_name(doc), None, "undetected");
    // An edit past the first line leaves the language alone.
    let doc = ed.open(Text::from("#!/usr/bin/env python\nx\n"), None);
    let v2 = ed.open_view(doc).unwrap();
    ed.set_focus(v2).unwrap();
    assert_eq!(ed.language_name(doc), Some("python"));
    ed.handle(&key('i'));
    ed.set_selection(v2, Selection::point(23)).unwrap();
    ed.handle(&key('y'));
    assert_eq!(ed.language_name(doc), Some("python"));
}
