//! Search and replace through keys and the command line.

use super::*;
use crate::{Event, KeyCode, KeyEvent, Modifiers};

fn key(c: char) -> Event {
    Event::Key(KeyEvent::new(KeyCode::Char(c), Modifiers::NONE))
}

fn press(ed: &mut Editor, keys: &str) {
    for c in keys.chars() {
        ed.handle(&key(c));
    }
}

fn special(ed: &mut Editor, code: KeyCode) {
    ed.handle(&Event::Key(KeyEvent::plain(code)));
}

fn editor(s: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

/// Types `keys` (then Esc) in a second view of `view`'s document, and
/// focuses `view` again: an edit that maps `view`'s selection without
/// moving it.
fn edit_in_other_view(ed: &mut Editor, view: ViewId, keys: &str) {
    let doc = ed.view(view).unwrap().doc();
    let other = ed.open_view(doc).unwrap();
    ed.set_focus(other).unwrap();
    press(ed, keys);
    special(ed, KeyCode::Esc);
    ed.set_focus(view).unwrap();
}

fn primary(ed: &Editor, view: ViewId) -> (usize, usize) {
    let r = *ed.selection(view).unwrap().primary();
    (r.start(), r.end())
}

fn text(ed: &Editor, view: ViewId) -> String {
    let (_, d) = ed.view_document(view).unwrap();
    d.text().to_string()
}

#[test]
fn incremental_search_selects_as_typed_and_esc_restores() {
    let (mut ed, v) = editor("one foo two fob three foo");
    assert_eq!(primary(&ed, v), (0, 1));
    press(&mut ed, "/fo");
    // The first match after the cursor, while typing.
    assert_eq!(primary(&ed, v), (4, 6));
    press(&mut ed, "b");
    assert_eq!(primary(&ed, v), (12, 15));
    assert!(ed.search_highlight().is_some());
    special(&mut ed, KeyCode::Esc);
    assert!(ed.prompt().is_none());
    assert_eq!(primary(&ed, v), (0, 1), "Esc restores the selection");
    assert_eq!(ed.search_pattern(), "", "and the pattern");
    // Enter keeps the match; n and N move.
    press(&mut ed, "/foo");
    special(&mut ed, KeyCode::Enter);
    assert_eq!(primary(&ed, v), (4, 7));
    press(&mut ed, "n");
    assert_eq!(primary(&ed, v), (22, 25));
    press(&mut ed, "n");
    assert_eq!(primary(&ed, v), (4, 7), "wrapped");
    assert!(ed.message().contains("wrapped"), "{}", ed.message());
    press(&mut ed, "N");
    assert_eq!(primary(&ed, v), (22, 25));
    // A pattern with no match restores the selection and says so.
    press(&mut ed, "/zzz");
    assert_eq!(primary(&ed, v), (22, 25));
    assert!(ed.message().contains("no match"), "{}", ed.message());
    special(&mut ed, KeyCode::Esc);
}

#[test]
fn backward_search_and_an_invalid_pattern() {
    let (mut ed, v) = editor("ab ab ab");
    press(&mut ed, "/ab");
    special(&mut ed, KeyCode::Enter);
    press(&mut ed, "n");
    assert_eq!(primary(&ed, v), (6, 8));
    press(&mut ed, "?ab");
    assert_eq!(primary(&ed, v), (3, 5));
    special(&mut ed, KeyCode::Enter);
    // `n` repeats backward now; `N` forward.
    press(&mut ed, "n");
    assert_eq!(primary(&ed, v), (0, 2));
    press(&mut ed, "N");
    assert_eq!(primary(&ed, v), (3, 5));
    // An unfinished pattern is reported and changes nothing.
    press(&mut ed, "/(");
    assert_eq!(primary(&ed, v), (3, 5));
    assert!(ed.message().contains("pattern"), "{}", ed.message());
    special(&mut ed, KeyCode::Esc);
}

#[test]
fn extend_mode_adds_matches_and_star_searches_the_selection() {
    let (mut ed, v) = editor("x.y and x.y and xzy");
    // Select "x.y" (three graphemes), make it the pattern.
    press(&mut ed, "v");
    press(&mut ed, "ll");
    assert_eq!(primary(&ed, v), (0, 3));
    // Helix's `*` (Stage 11b-1 T4): word boundaries where the selection
    // starts and ends a word.
    press(&mut ed, "*");
    assert_eq!(ed.search_pattern(), r"\bx\.y\b");
    // In extend mode n adds the next match as a new selection.
    press(&mut ed, "n");
    let ranges: Vec<(usize, usize)> = ed
        .selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.start(), r.end()))
        .collect();
    assert_eq!(ranges, [(0, 3), (8, 11)], "xzy is not a match");
    // Clearing the highlight keeps the pattern.
    ed.run_named(
        "search-clear",
        &crate::Context {
            view: None,
            count: None,
            arg: None,
        },
    );
    assert!(ed.search_highlight().is_none());
    assert_eq!(ed.search_pattern(), r"\bx\.y\b");
}

#[test]
fn accepting_an_empty_reverse_search_keeps_the_previous_direction() {
    let (mut ed, v) = editor("x x x x");
    press(&mut ed, "/x");
    special(&mut ed, KeyCode::Enter);
    assert_eq!(primary(&ed, v), (2, 3));

    press(&mut ed, "?");
    special(&mut ed, KeyCode::Enter);
    press(&mut ed, "n");
    assert_eq!(primary(&ed, v), (4, 5));
}

#[test]
fn opening_a_search_prompt_supersedes_an_in_flight_repeat() {
    let input = format!("x x x {}", " ".repeat(INLINE_MAX));
    let (mut ed, v) = editor(&input);
    ed.write_register('/', vec!["x".into()]).unwrap();
    press(&mut ed, "2n");
    let Some(Request::Search(job)) = ed.take_requests().pop() else {
        panic!("expected a search job");
    };

    press(&mut ed, "/");
    ed.search_done(job.run());
    assert_eq!(
        primary(&ed, v),
        (0, 1),
        "the old repeat must not move the prompt's selection"
    );
    assert!(
        ed.take_requests().is_empty(),
        "the old count must not continue"
    );
}

#[test]
fn replace_in_selections_and_in_the_whole_text() {
    let (mut ed, v) = editor("a=1 b=2\nc=3");
    ed.command_line(r"%s/(\w)=(\d)/$2-$1/");
    assert_eq!(text(&ed, v), "1-a 2-b\n3-c");
    assert_eq!(ed.message(), "3 replacements");
    // One undo step.
    ed.handle(&Event::Key(KeyEvent::new(
        KeyCode::Char('u'),
        Modifiers::NONE,
    )));
    assert_eq!(text(&ed, v), "a=1 b=2\nc=3");
    // In the selections only: select the first line, then :s.
    press(&mut ed, "x");
    ed.command_line("s/=/:/");
    assert_eq!(text(&ed, v), "a:1 b:2\nc=3");
    // Any delimiter, an escaped one, and the i flag.
    ed.command_line(r"%s#A:1#\#X#i");
    assert_eq!(text(&ed, v), "#X b:2\nc=3");
    ed.command_line("%s/zz/y/");
    assert_eq!(ed.message(), "no match for zz");
    ed.command_line("%s/x");
    assert!(ed.message().starts_with("usage"), "{}", ed.message());
}

#[test]
fn substitution_specs_parse() {
    assert_eq!(
        parse_substitution("/a/b/"),
        Some(("a".to_owned(), "b".to_owned()))
    );
    assert_eq!(
        parse_substitution("/a/b"),
        Some(("a".to_owned(), "b".to_owned()))
    );
    assert_eq!(
        parse_substitution("|a\\|b|c|i"),
        Some(("(?i)a\\|b".to_owned(), "c".to_owned()))
    );
    // Other escapes stay for the regex.
    assert_eq!(
        parse_substitution(r"/\d+/n/g"),
        Some((r"\d+".to_owned(), "n".to_owned()))
    );
    assert_eq!(parse_substitution("/a"), None);
    assert_eq!(parse_substitution("//b/"), None);
    assert_eq!(parse_substitution("/a/b/x"), None);
    assert_eq!(parse_substitution("aa/b/"), None);
}

/// A large document is searched by request; the result is applied if it
/// is the latest, mapped through edits made meanwhile.
#[test]
fn large_documents_are_searched_by_request() {
    let big = format!("{}needle{}", "x".repeat(INLINE_MAX), "y".repeat(10));
    let (mut ed, v) = editor(&big);
    press(&mut ed, "/needle");
    let jobs: Vec<SearchJob> = ed
        .take_requests()
        .into_iter()
        .filter_map(|r| match r {
            Request::Search(job) => Some(job),
            _ => None,
        })
        .collect();
    // One request per keystroke; only the last counts.
    assert_eq!(jobs.len(), 6);
    assert!(ed.message().contains("searching"), "{}", ed.message());
    assert_eq!(primary(&ed, v), (0, 1), "nothing applied yet");
    // An older search's result is ignored.
    ed.search_done(jobs[0].run());
    assert_eq!(primary(&ed, v), (0, 1));
    ed.search_done(jobs[5].run());
    assert_eq!(primary(&ed, v), (INLINE_MAX, INLINE_MAX + 6));
    special(&mut ed, KeyCode::Enter);

    // A result for an older revision is mapped through the edit.
    press(&mut ed, "gg");
    press(&mut ed, "n");
    let job = match ed.take_requests().pop() {
        Some(Request::Search(job)) => job,
        other => panic!("{other:?}"),
    };
    // Edited from another view: this view's selection is only mapped (an
    // edit here moves it, and then the result is dropped).
    edit_in_other_view(&mut ed, v, "iab");
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), (INLINE_MAX + 2, INLINE_MAX + 8));

    // Esc while a search runs: its result is dropped.
    press(&mut ed, "gg/nee");
    let job = match ed.take_requests().pop() {
        Some(Request::Search(job)) => job,
        other => panic!("{other:?}"),
    };
    special(&mut ed, KeyCode::Esc);
    let before = primary(&ed, v);
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), before);
}

/// A backslash before a delimiter that is a regex meta character keeps it
/// literal in the pattern: `:%s|a\|b|X|` replaces the text `a|b`, not
/// every `a` or `b` (review finding, Stage 7).
#[test]
fn an_escaped_meta_delimiter_stays_literal() {
    let (mut ed, v) = editor("a|b a b");
    ed.command_line(r"%s|a\|b|X|");
    assert_eq!(text(&ed, v), "X a b");
    let (mut ed, v) = editor("1.5 105");
    ed.command_line(r"%s.1\.5.X.");
    assert_eq!(text(&ed, v), "X 105");
    // A `$` delimiter escaped in the replacement is a literal `$`.
    let (mut ed, v) = editor("ab");
    ed.command_line(r"%s$a$\$$");
    assert_eq!(text(&ed, v), "$b");
    // A delimiter that is not a meta character still just becomes itself.
    let (mut ed, v) = editor("a/b");
    ed.command_line(r"%s/a\/b/X/");
    assert_eq!(text(&ed, v), "X");
}

fn big_with(prefix: &str) -> String {
    format!("{prefix}{}", "x".repeat(INLINE_MAX))
}

fn search_job(ed: &mut Editor) -> SearchJob {
    match ed.take_requests().pop() {
        Some(Request::Search(job)) => job,
        other => panic!("{other:?}"),
    }
}

/// `*` changes the pattern: a search still running for the old one is
/// dropped when it finishes (review finding, Stage 7).
#[test]
fn star_drops_a_pending_search_for_the_old_pattern() {
    let (mut ed, v) = editor(&big_with("a needle "));
    press(&mut ed, "/needle");
    let job = search_job(&mut ed);
    special(&mut ed, KeyCode::Enter);
    assert_eq!(primary(&ed, v), (0, 1));
    press(&mut ed, "*");
    assert_eq!(ed.search_pattern(), r"\ba\b");
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), (0, 1), "the stale result is not applied");
}

/// So does a replacement, which also sets the pattern.
#[test]
fn replace_drops_a_pending_search() {
    let (mut ed, v) = editor(&big_with("a needle "));
    press(&mut ed, "/needle");
    let job = search_job(&mut ed);
    special(&mut ed, KeyCode::Enter);
    ed.command_line("%s/zzz/q/");
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), (0, 1));
}

/// A match whose text was edited while it was searched for is not
/// selected: mapping its ends forward does not prove it still matches
/// (review finding, Stage 7). Edited from another view, so this view's
/// selection is only mapped.
#[test]
fn a_match_edited_during_the_search_is_dropped() {
    let (mut ed, v) = editor(&big_with("a\nneedle\n"));
    press(&mut ed, "/needle");
    let job = search_job(&mut ed);
    special(&mut ed, KeyCode::Enter);
    // Insert inside the match: "nQeedle".
    edit_in_other_view(&mut ed, v, "jliQ");
    assert!(text(&ed, v).starts_with("a\nnQeedle\n"));
    let before = primary(&ed, v);
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), before, "the edited text is not selected");
    assert!(ed.message().contains("changed"), "{}", ed.message());
}

/// Esc restores whether highlights were shown, with the old pattern
/// (review finding, Stage 7).
#[test]
fn esc_restores_highlight_visibility() {
    let (mut ed, _v) = editor("foo bar foo");
    press(&mut ed, "/foo");
    special(&mut ed, KeyCode::Enter);
    assert!(ed.search_highlight().is_some());
    ed.command_line("noh");
    assert!(ed.search_highlight().is_none());
    press(&mut ed, "/bar");
    assert!(ed.search_highlight().is_some(), "shown while typing");
    special(&mut ed, KeyCode::Esc);
    assert_eq!(ed.search_pattern(), "foo");
    assert!(ed.search_highlight().is_none(), "hidden again, as before");
}

/// Stage 7c review R7: Enter on a pattern that does not compile keeps the
/// prompt open with the error (it never accepts the last valid prefix
/// instead); correcting it and Enter accepts the corrected pattern.
#[test]
fn enter_on_an_invalid_pattern_keeps_the_prompt() {
    let (mut ed, v) = editor("abc abc a[c");
    press(&mut ed, "/a[");
    assert!(ed.message().contains("pattern"), "{}", ed.message());
    special(&mut ed, KeyCode::Enter);
    assert!(
        matches!(
            ed.prompt().map(|p| p.kind()),
            Some(PromptKind::Search { .. })
        ),
        "the prompt stays open"
    );
    assert_eq!(ed.prompt().unwrap().input(), "a[");
    assert!(ed.message().contains("pattern"), "{}", ed.message());
    // Corrected: Enter accepts the corrected pattern.
    special(&mut ed, KeyCode::Backspace);
    press(&mut ed, "\\[");
    special(&mut ed, KeyCode::Enter);
    assert!(ed.prompt().is_none());
    assert_eq!(ed.search_pattern(), "a\\[");
    assert_eq!(primary(&ed, v), (8, 10));
}

/// Esc on an invalid pattern brings back the search from before the
/// prompt.
#[test]
fn esc_on_an_invalid_pattern_restores_the_previous_search() {
    let (mut ed, v) = editor("abc abc");
    press(&mut ed, "/bc");
    special(&mut ed, KeyCode::Enter);
    assert_eq!(primary(&ed, v), (1, 3));
    press(&mut ed, "/a[");
    special(&mut ed, KeyCode::Enter);
    special(&mut ed, KeyCode::Esc);
    assert!(ed.prompt().is_none());
    assert_eq!(ed.search_pattern(), "bc");
    assert_eq!(primary(&ed, v), (1, 3));
}

/// A pattern made invalid while a background search for its valid prefix
/// runs: the result is dropped, and Enter still keeps the prompt.
#[test]
fn an_invalid_pattern_drops_a_pending_search() {
    let (mut ed, v) = editor(&big_with("a needle "));
    press(&mut ed, "/needle");
    let job = search_job(&mut ed);
    press(&mut ed, "(");
    special(&mut ed, KeyCode::Enter);
    assert!(ed.prompt().is_some());
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), (0, 1), "the old result is not applied");
}

/// Stage 10b #14: in a replacement, `\\` is one backslash (the regex
/// crate's replacement syntax takes `\` literally, so it was written
/// twice). In the pattern it stays the regex escape for a backslash.
#[test]
fn a_doubled_backslash_in_a_replacement_is_one_backslash() {
    assert_eq!(
        parse_substitution(r"/a/x\\y/"),
        Some(("a".to_owned(), r"x\y".to_owned()))
    );
    assert_eq!(
        parse_substitution(r"/\\/\\\\/"),
        Some((r"\\".to_owned(), r"\\".to_owned())),
        "a backslash in the pattern, two in the replacement"
    );
    // Through the command: `C:\dir` becomes `C:/dir` and back.
    let mut ed = Editor::new(40, 5);
    let doc = ed.open(Text::from(r"C:\dir"), None);
    let view = ed.open_view(doc).unwrap();
    let _ = view;
    ed.command_line(r"%s/\\/\//");
    assert_eq!(ed.document(doc).unwrap().text().to_string(), "C:/dir");
    ed.command_line(r"%s|/|\\|");
    assert_eq!(ed.document(doc).unwrap().text().to_string(), r"C:\dir");
}

/// A review on `stage-11b` (P2): a background search's late result must
/// not replace a selection the user moved after starting it. `n`, then
/// `l` before the result: the result is dropped, so the next `d` deletes
/// what `l` selected, not the match.
#[test]
fn a_late_result_does_not_replace_a_selection_the_user_moved() {
    let (mut ed, v) = editor(&big_with("ab needle "));
    press(&mut ed, "/needle");
    let job = search_job(&mut ed);
    ed.search_done(job.run());
    special(&mut ed, KeyCode::Enter);
    assert_eq!(primary(&ed, v), (3, 9));
    press(&mut ed, "n");
    let job = search_job(&mut ed);
    press(&mut ed, "l");
    let moved = primary(&ed, v);
    assert_ne!(moved, (3, 9));
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), moved, "the late result is dropped");
    press(&mut ed, "d");
    assert!(
        text(&ed, v).starts_with("ab needle"),
        "d did not delete the match"
    );
}

/// An edit around the match (not in it), made in another view of the
/// same document, keeps it valid: the match (and this view's selection)
/// are mapped forward.
#[test]
fn a_match_edited_around_from_another_view_is_still_selected() {
    let (mut ed, v) = editor(&big_with("a\nneedle\n"));
    press(&mut ed, "/needle");
    let job = search_job(&mut ed);
    special(&mut ed, KeyCode::Enter);
    edit_in_other_view(&mut ed, v, "iQ");
    assert!(text(&ed, v).starts_with("Qa\nneedle\n"));
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), (3, 9));
}

/// Typing in the view after `n` moves its selection too: the late result
/// is dropped, so the next key types where the user was typing.
#[test]
fn a_late_result_does_not_redirect_typing_in_the_same_view() {
    let (mut ed, v) = editor(&big_with("ab needle "));
    press(&mut ed, "/needle");
    let job = search_job(&mut ed);
    ed.search_done(job.run());
    special(&mut ed, KeyCode::Enter);
    press(&mut ed, "gg");
    press(&mut ed, "n");
    let job = search_job(&mut ed);
    press(&mut ed, "iQ");
    let typing = primary(&ed, v);
    ed.search_done(job.run());
    assert_eq!(primary(&ed, v), typing);
    press(&mut ed, "R");
    special(&mut ed, KeyCode::Esc);
    assert!(
        text(&ed, v).starts_with("QRab needle "),
        "{:?}",
        &text(&ed, v)[..12]
    );
}

/// A review on `stage-11b` (P2): Enter on a pattern whose result has not
/// arrived yet, and it has no match: the selection from before the prompt
/// comes back, as it does when the result arrives before Enter.
#[test]
fn enter_before_a_no_match_result_still_restores_the_selection() {
    for wait in [true, false] {
        let (mut ed, v) = editor(&big_with("a needle "));
        press(&mut ed, "/needle");
        let job = search_job(&mut ed);
        ed.search_done(job.run());
        assert_eq!(primary(&ed, v), (2, 8));
        press(&mut ed, "z");
        let job = search_job(&mut ed);
        if wait {
            ed.search_done(job.run());
            special(&mut ed, KeyCode::Enter);
        } else {
            special(&mut ed, KeyCode::Enter);
            ed.search_done(job.run());
        }
        assert_eq!(primary(&ed, v), (0, 1), "wait {wait}: restored");
        assert!(ed.message().contains("no match"), "{}", ed.message());
        assert_eq!(ed.search_pattern(), "needlez", "wait {wait}");
    }
}

/// Inserts `s` at offset `at` on behalf of a second view of `view`'s
/// document (works with the prompt open: no keys).
fn insert_from_other_view(ed: &mut Editor, view: ViewId, at: usize, s: &str) {
    let doc = ed.view(view).unwrap().doc();
    let other = ed.open_view(doc).unwrap();
    let len = ed.document(doc).unwrap().text().byte_len();
    let changes = ChangeSet::from_edits(len, [(at..at, s)]).unwrap();
    ed.commit(other, Transaction::new(changes, None)).unwrap();
}

/// A review on `stage-11b` (P2): the selection a search restores was
/// taken before a sibling pane's edit, and its offsets went back
/// unmapped, selecting other text. It is mapped forward like the match:
/// `needle` at 4..10, then `XYZ` inserted at 0 from another pane, then
/// the restore selects `needle` at 7..13. Both ways a restore happens:
/// a no-match result after Enter, and Esc.
#[test]
fn a_restored_selection_follows_a_sibling_panes_edit() {
    for esc in [false, true] {
        let (mut ed, v) = editor(&big_with("abc needle "));
        press(&mut ed, "/needle");
        let job = search_job(&mut ed);
        ed.search_done(job.run());
        special(&mut ed, KeyCode::Enter);
        assert_eq!(primary(&ed, v), (4, 10));
        press(&mut ed, "/needlez");
        let job = search_job(&mut ed);
        if esc {
            insert_from_other_view(&mut ed, v, 0, "XYZ");
            special(&mut ed, KeyCode::Esc);
        } else {
            special(&mut ed, KeyCode::Enter);
            insert_from_other_view(&mut ed, v, 0, "XYZ");
            ed.search_done(job.run());
            assert!(ed.message().contains("no match"), "{}", ed.message());
        }
        assert_eq!(primary(&ed, v), (7, 13), "esc {esc}");
        assert_eq!(&text(&ed, v)[7..13], "needle");
    }
}

/// A review on `stage-11b`: the selection the prompt opened on cannot be
/// mapped once its revision has left a short revision log. Typing more of
/// the pattern then cannot search from it; the status line says why,
/// instead of the preview silently staying where it was.
#[test]
fn an_evicted_origin_while_typing_says_why_the_preview_stays() {
    use crate::document::{Document, RevisionLog};
    use std::num::NonZeroUsize;
    let mut ed = Editor::new(80, 24);
    let log = RevisionLog::with_limits(NonZeroUsize::new(1).unwrap(), usize::MAX);
    let v = ed.open_document(Document::new(Text::from("abc needle"), None).with_log(log));
    press(&mut ed, "/ne");
    assert_eq!(primary(&ed, v), (4, 6));
    insert_from_other_view(&mut ed, v, 0, "X");
    insert_from_other_view(&mut ed, v, 0, "Y");
    let before = primary(&ed, v);
    press(&mut ed, "e");
    assert_eq!(primary(&ed, v), before, "nothing to search from");
    assert!(
        ed.message().contains("changed too much"),
        "{:?}",
        ed.message()
    );
}
