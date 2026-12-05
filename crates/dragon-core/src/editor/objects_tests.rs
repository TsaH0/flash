//! Stage 11b-2: `m i`/`m a` (the owner's seek rule), `m m`, `[ p`/`] p`
//! through the keys, as Helix 25.07.1's `select_textobject`,
//! `match_brackets` and `goto_*_paragraph`.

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

fn selected(ed: &Editor, v: ViewId) -> Vec<String> {
    let t = text(ed, v);
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| t[r.start()..r.end()].to_owned())
        .collect()
}

fn at(ed: &mut Editor, v: ViewId, spans: &[(usize, usize)]) {
    let rs = spans.iter().map(|&(a, h)| Range::new(a, h));
    ed.set_selection(v, Selection::new(rs, 0).unwrap()).unwrap();
}

fn mode(ed: &Editor, v: ViewId) -> ModeId {
    ed.view(v).unwrap().mode()
}

#[test]
fn mi_and_ma_keys() {
    // (text, cursor, keys, selected, what `d` leaves)
    let cases = [
        ("foo bar baz", 5, "m i w", "bar", "foo  baz"),
        ("foo bar baz", 5, "m a w", "bar ", "foo baz"),
        ("a foo.bar b", 3, "m i W", "foo.bar", "a  b"),
        ("one\ntwo\n\nthree\n", 1, "m i p", "one\ntwo\n", "\nthree\n"),
        ("one\ntwo\n\nthree\n", 1, "m a p", "one\ntwo\n\n", "three\n"),
        ("f(a, b)", 3, "m i (", "a, b", "f()"),
        ("f(a, b)", 3, "m a )", "(a, b)", "f"),
        ("say \"hi\" ok", 6, "m a \"", "\"hi\"", "say  ok"),
        ("[x (y) z]", 4, "m i m", "y", "[x () z]"),
        ("[x (y) z]", 1, "m a m", "[x (y) z]", ""),
    ];
    for (s, cursor, keys, want, after) in cases {
        let (mut ed, v) = editor(s);
        at(&mut ed, v, &[(cursor, cursor + 1)]);
        press(&mut ed, keys);
        assert_eq!(selected(&ed, v), [want], "{s:?} {keys}");
        press(&mut ed, "d");
        assert_eq!(text(&ed, v), after, "{s:?} {keys} d");
    }
    // Select mode: the same objects, and it stays select mode (Helix's
    // `apply_motion`).
    let (mut ed, v) = editor("f(a, b)");
    at(&mut ed, v, &[(3, 4)]);
    press(&mut ed, "v m i (");
    assert_eq!(selected(&ed, v), ["a, b"]);
    assert_eq!(mode(&ed, v), ModeId::EXTEND);
    press(&mut ed, "m a (");
    assert_eq!(selected(&ed, v), ["(a, b)"]);
    covers(&ed, &["select m i", "select m a"]);
    let (mut ed, v) = editor("x y");
    press(&mut ed, "m i w m a w");
    let _ = v;
    covers(&ed, &["normal m i", "normal m a"]);
}

/// Review Focus 1: between two pairs, the next one, never the one behind.
#[test]
fn the_seek_never_looks_back() {
    let (mut ed, v) = editor("(a) x (b)");
    at(&mut ed, v, &[(4, 5)]);
    press(&mut ed, "m i (");
    assert_eq!(selected(&ed, v), ["b"]);
    let (mut ed, v) = editor("(a) x");
    at(&mut ed, v, &[(4, 5)]);
    press(&mut ed, "m i (");
    assert_eq!(selected(&ed, v), ["x"], "nothing changes");
    assert_eq!(ed.message(), "no \"(\" pair on the line");
    // Quotes: on either delimiter, that pair; else forward on the line.
    let (mut ed, v) = editor(r#"a "b" c "d""#);
    at(&mut ed, v, &[(4, 5)]);
    press(&mut ed, "m i \"");
    assert_eq!(selected(&ed, v), ["b"]);
    at(&mut ed, v, &[(6, 7)]);
    press(&mut ed, "m i \"");
    assert_eq!(selected(&ed, v), ["d"]);
}

#[test]
fn several_cursors_each_their_own_pair() {
    let (mut ed, v) = editor("(ab) [cd] (ef)");
    at(&mut ed, v, &[(1, 2), (6, 7), (11, 12)]);
    press(&mut ed, "m i m");
    assert_eq!(selected(&ed, v), ["ab", "cd", "ef"]);
    press(&mut ed, "m a m");
    assert_eq!(selected(&ed, v), ["(ab)", "[cd]", "(ef)"]);
}

#[test]
fn other_object_chars() {
    let (mut ed, v) = editor("abc def");
    at(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "m i z");
    assert_eq!(
        selected(&ed, v),
        ["b"],
        "an unknown letter leaves the selection"
    );
    press(&mut ed, "m i g");
    assert_eq!(selected(&ed, v), ["b"]);
    assert_eq!(
        ed.message(),
        "no diff for this document (no version control)"
    );
    // A key that is not a char cancels.
    press(&mut ed, "m i ret");
    assert_eq!(selected(&ed, v), ["b"]);
    assert!(!ed.awaiting_input());
}

#[test]
fn m_m_jumps_and_extends() {
    let (mut ed, v) = editor("a (b [c] d) e");
    at(&mut ed, v, &[(2, 3)]);
    press(&mut ed, "m m");
    assert_eq!(ed.selection(v).unwrap().primary().span(), 10..11);
    press(&mut ed, "m m");
    assert_eq!(ed.selection(v).unwrap().primary().span(), 2..3);
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "m m");
    assert_eq!(selected(&ed, v), ["a"], "not on a bracket: unchanged");
    // Select mode extends from the anchor.
    at(&mut ed, v, &[(5, 6)]);
    press(&mut ed, "v m m");
    assert_eq!(selected(&ed, v), ["[c]"]);
    covers(&ed, &["normal m m", "select m m"]);
}

#[test]
fn paragraph_jumps() {
    let s = "one\ntwo\n\nthree\nfour\n\nfive\n";
    let (mut ed, v) = editor(s);
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "] p");
    assert_eq!(selected(&ed, v), ["one\ntwo\n\n"]);
    press(&mut ed, "] p");
    assert_eq!(selected(&ed, v), ["three\nfour\n\n"]);
    press(&mut ed, "[ p");
    assert_eq!(
        selected(&ed, v),
        ["three\nfour\n\n"],
        "back to its start, facing back"
    );
    let r = *ed.selection(v).unwrap().primary();
    assert!(r.head() < r.anchor());
    let (mut ed, v) = editor(s);
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "2 ] p");
    assert_eq!(selected(&ed, v), ["one\ntwo\n\nthree\nfour\n\n"]);
    // Select mode keeps the anchor.
    let (mut ed, v) = editor(s);
    at(&mut ed, v, &[(0, 1)]);
    press(&mut ed, "v ] p ] p");
    assert_eq!(selected(&ed, v), ["one\ntwo\n\nthree\nfour\n\n"]);
    press(&mut ed, "[ p");
    assert_eq!(selected(&ed, v), ["one\ntwo\n\n"]);
    covers(&ed, &["select ] p", "select [ p"]);
    let (mut ed, v) = editor(s);
    at(&mut ed, v, &[(9, 10)]);
    press(&mut ed, "[ p ] p");
    let _ = v;
    covers(&ed, &["normal ] p", "normal [ p"]);
}

// ---- Task 3: tree-sitter objects through the worker (answered by hand) ----

use crate::syntax::{LanguageInfo, ObjectAnswer, ObjectKind, ObjectQuery, SyntaxDone, SyntaxJob};

fn lang_editor(text: &str, path: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    for (name, ext) in [("rust", "rs"), ("toml", "toml")] {
        ed.register_language(
            LanguageInfo {
                name: name.into(),
                extensions: vec![ext.into()],
                first_lines: vec![],
            },
            Owner::BUILTIN,
        )
        .unwrap();
    }
    let doc = ed.open(Text::from(text), Some(path.into()));
    let view = ed.open_view(doc).unwrap();
    ed.take_requests();
    (ed, view)
}

/// The object query the last keys sent, and its job.
fn object_job(ed: &mut Editor) -> Option<(SyntaxJob, ObjectQuery)> {
    ed.take_requests().into_iter().find_map(|r| match r {
        Request::Syntax(job) => {
            let q = *job.objects.clone()?;
            Some((job, q))
        }
        _ => None,
    })
}

fn answer(
    job: &SyntaxJob,
    q: &ObjectQuery,
    ranges: Vec<Option<(usize, usize)>>,
    missing: bool,
) -> SyntaxDone {
    SyntaxDone {
        doc: job.doc,
        job: job.job,
        revision: job.revision,
        language: job.language.clone(),
        windows: job.windows.clone(),
        spans: Vec::new(),
        captures: std::sync::Arc::from(Vec::new()),
        error: None,
        objects: Some(ObjectAnswer {
            id: q.id,
            ranges,
            missing,
            nodes: Vec::new(),
        }),
    }
}

fn spans_of(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.anchor(), r.head()))
        .collect()
}

const RUST: &str = "fn a() {\n    x;\n}\n";

#[test]
fn mi_f_selects_after_the_answer() {
    let (mut ed, v) = lang_editor(RUST, "a.rs");
    at(&mut ed, v, &[(13, 14)]);
    press(&mut ed, "m i f");
    assert_eq!(spans_of(&ed, v), [(13, 14)], "nothing until the answer");
    let (job, q) = object_job(&mut ed).expect("an object query");
    assert!(job.windows.is_empty(), "no highlighting asked");
    assert_eq!(q.object, "function");
    assert_eq!(q.kind, ObjectKind::Select { around: false });
    assert_eq!(q.ranges, [(13, 14)]);
    ed.syntax_done(answer(&job, &q, vec![Some((7, 18))], false));
    assert_eq!(spans_of(&ed, v), [(7, 18)]);
    // Around a parameter, in select mode (it stays select mode).
    press(&mut ed, "v m a a");
    let (job, q) = object_job(&mut ed).unwrap();
    assert_eq!(
        (q.object, q.kind),
        ("parameter", ObjectKind::Select { around: true })
    );
    ed.syntax_done(answer(&job, &q, vec![Some((3, 5))], false));
    assert_eq!(spans_of(&ed, v), [(3, 5)]);
    assert_eq!(mode(&ed, v), ModeId::EXTEND);
    // Every tree-sitter object char asks for its object.
    for (ch, object) in [
        ('t', "class"),
        ('c', "comment"),
        ('T', "test"),
        ('e', "entry"),
    ] {
        press(&mut ed, "esc m i");
        ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Char(ch))));
        assert_eq!(object_job(&mut ed).unwrap().1.object, object, "{ch}");
    }
}

/// Review Focus 2: an answer is dropped after a motion, an edit, a focus
/// change, and for another pane of the same document with the same
/// selection.
#[test]
fn stale_answers_are_dropped() {
    type Interfere = fn(&mut Editor, ViewId);
    let cases: [(&str, Interfere); 4] = [
        ("a motion", |ed, _| {
            press(ed, "l");
        }),
        ("an edit", |ed, v| {
            let len = ed.view_document(v).unwrap().1.text().byte_len();
            let changes = crate::ChangeSet::from_edits(len, [(0..0, "X")]).unwrap();
            ed.commit(v, crate::Transaction::new(changes, None))
                .unwrap();
            ed.set_selection(v, Selection::single(Range::new(14, 15)))
                .unwrap();
        }),
        ("a focus change", |ed, _| {
            let doc = ed.view(ed.focus().unwrap()).unwrap().doc();
            let other = ed.open(Text::from("other"), None);
            ed.open_view(other).unwrap();
            let _ = doc;
        }),
        ("a sibling pane", |ed, v| {
            press(ed, "C-w v");
            let b = ed.focus().unwrap();
            assert_ne!(b, v);
            let sel = ed.selection(v).unwrap().clone();
            ed.set_selection(b, sel).unwrap();
        }),
    ];
    for (what, interfere) in cases {
        let (mut ed, v) = lang_editor(RUST, "a.rs");
        at(&mut ed, v, &[(13, 14)]);
        press(&mut ed, "m i f");
        let (job, q) = object_job(&mut ed).unwrap();
        interfere(&mut ed, v);
        let before: Vec<_> = ed.views().map(|(id, _)| (id, spans_of(&ed, id))).collect();
        ed.syntax_done(answer(&job, &q, vec![Some((7, 18))], false));
        let after: Vec<_> = ed.views().map(|(id, _)| (id, spans_of(&ed, id))).collect();
        assert_eq!(after, before, "{what}: dropped");
    }
}

/// Owner syntax review: `m i f`, then `/`, then the answer: the selection
/// changed under the open search prompt. Opening a prompt drops the
/// request, so neither an answer under the prompt nor one after it is
/// dismissed changes the selection.
#[test]
fn review_a_prompt_drops_a_pending_object_answer() {
    for dismiss in [false, true] {
        let (mut ed, v) = lang_editor(RUST, "a.rs");
        at(&mut ed, v, &[(13, 14)]);
        press(&mut ed, "m i f");
        let (job, q) = object_job(&mut ed).unwrap();
        press(&mut ed, "/");
        if dismiss {
            press(&mut ed, "esc");
        }
        ed.syntax_done(answer(&job, &q, vec![Some((7, 18))], false));
        assert_eq!(spans_of(&ed, v), [(13, 14)], "dismissed: {dismiss}");
    }
}

#[test]
fn missing_objects_and_no_tree_say_why() {
    // The worker reports a missing capture or query: the selection stays.
    let (mut ed, v) = lang_editor("[a]\nb = 1\n", "a.toml");
    at(&mut ed, v, &[(5, 6)]);
    press(&mut ed, "m i f");
    let (job, q) = object_job(&mut ed).unwrap();
    ed.syntax_done(answer(&job, &q, vec![None], true));
    assert_eq!(spans_of(&ed, v), [(5, 6)]);
    assert_eq!(ed.message(), "no function object for toml");
    // No object found where the capture exists: unchanged, quietly.
    let (mut ed, v) = lang_editor(RUST, "a.rs");
    at(&mut ed, v, &[(13, 14)]);
    press(&mut ed, "] T");
    let (job, q) = object_job(&mut ed).unwrap();
    ed.syntax_done(answer(&job, &q, vec![None], false));
    assert_eq!(spans_of(&ed, v), [(13, 14)]);
    // A document without a syntax tree: no request.
    let (mut ed, v) = editor("plain text");
    at(&mut ed, v, &[(1, 2)]);
    press(&mut ed, "m i f");
    assert!(object_job(&mut ed).is_none());
    assert_eq!(
        ed.message(),
        "no syntax tree for function objects in this document"
    );
}

#[test]
fn goto_keys() {
    let objects = [
        ('f', "function"),
        ('t', "class"),
        ('a', "parameter"),
        ('c', "comment"),
        ('e', "entry"),
        ('T', "test"),
    ];
    for (ch, object) in objects {
        for (bracket, forward) in [(']', true), ('[', false)] {
            // Normal mode: the object, head at its end going forward and
            // at its start going back; `count` goes to the worker.
            let (mut ed, v) = lang_editor(RUST, "a.rs");
            at(&mut ed, v, &[(9, 10)]);
            press(&mut ed, "2");
            for c in [bracket, ch] {
                ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Char(c))));
            }
            let (job, q) = object_job(&mut ed).unwrap();
            assert_eq!(
                (q.object, q.kind, q.count),
                (object, ObjectKind::Goto { forward }, 2)
            );
            ed.syntax_done(answer(&job, &q, vec![Some((3, 6))], false));
            let want = if forward { (3, 6) } else { (6, 3) };
            assert_eq!(spans_of(&ed, v), [want], "{bracket}{ch}");
            // Select mode keeps the anchor.
            let (mut ed, v) = lang_editor(RUST, "a.rs");
            at(&mut ed, v, &[(9, 10)]);
            press(&mut ed, "v");
            for c in [bracket, ch] {
                ed.handle(&Event::Key(KeyEvent::plain(KeyCode::Char(c))));
            }
            let (job, q) = object_job(&mut ed).unwrap();
            let target = if forward { (12, 16) } else { (1, 4) };
            ed.syntax_done(answer(&job, &q, vec![Some(target)], false));
            let want = if forward { (9, 16) } else { (9, 1) };
            assert_eq!(spans_of(&ed, v), [want], "select {bracket}{ch}");
        }
    }
    // One test presses every row (the claims below need one editor).
    let (mut ed, _) = lang_editor(RUST, "a.rs");
    press(
        &mut ed,
        "] f [ f ] t [ t ] a [ a ] c [ c ] e [ e ] T [ T v ] f [ f ] t [ t ] a [ a ] c [ c ] e [ e ] T [ T",
    );
    covers(
        &ed,
        &[
            "normal ] f",
            "normal [ f",
            "normal ] t",
            "normal [ t",
            "normal ] a",
            "normal [ a",
            "normal ] c",
            "normal [ c",
            "normal ] e",
            "normal [ e",
            "normal ] T",
            "normal [ T",
            "select ] f",
            "select [ f",
            "select ] t",
            "select [ t",
            "select ] a",
            "select [ a",
            "select ] c",
            "select [ c",
            "select ] e",
            "select [ e",
            "select ] T",
            "select [ T",
        ],
    );
}

/// Owner decision 4: refused in a replay, with no request, and no late
/// answer can move the selection afterwards.
#[test]
fn refused_in_a_replay() {
    let (mut ed, v) = lang_editor(RUST, "a.rs");
    at(&mut ed, v, &[(13, 14)]);
    ed.write_register('@', vec!["]fmif".into()]).unwrap();
    press(&mut ed, "q");
    assert_eq!(ed.message(), "tree-sitter objects do not run in macros");
    assert!(object_job(&mut ed).is_none(), "no worker request");
    assert_eq!(spans_of(&ed, v), [(13, 14)]);
    // A late answer for any id finds nothing waiting.
    let job = SyntaxJob {
        doc: ed.view(v).unwrap().doc(),
        job: 99,
        revision: ed.view_document(v).unwrap().1.revision(),
        language: "rust".into(),
        edits: crate::syntax::Edits::Reset,
        text: Text::from(RUST),
        windows: Vec::new(),
        objects: None,
    };
    for id in 0..4 {
        let q = ObjectQuery {
            id,
            object: "function",
            kind: ObjectKind::Goto { forward: true },
            ranges: vec![(13, 14)],
            count: 1,
        };
        ed.syntax_done(answer(&job, &q, vec![Some((0, 18))], false));
    }
    assert_eq!(spans_of(&ed, v), [(13, 14)]);
}

/// Review of `8fb3eda` (Medium): an object answer arriving after `syntax`
/// was turned off (or the language changed) still moved the selection;
/// highlighting drops such a job by its session, objects did not.
#[test]
fn review_an_answer_after_syntax_is_turned_off_is_dropped() {
    let (mut ed, v) = lang_editor("fn x() {}\n", "a.rs");
    ed.set_selection(v, Selection::point(3)).unwrap();
    press(&mut ed, "m a f");
    let (job, q) = object_job(&mut ed).unwrap();
    ed.load_config("test", Some("[options]\nsyntax = false\n"));
    let before = ed.selection(v).cloned();
    ed.syntax_done(answer(&job, &q, vec![Some((0, 9))], false));
    assert_eq!(ed.selection(v), before.as_ref(), "syntax off");
    // A language change: a new session, so the old answer is not its.
    let (mut ed, v) = lang_editor("fn x() {}\n", "a.rs");
    ed.set_selection(v, Selection::point(3)).unwrap();
    press(&mut ed, "m a f");
    let (job, q) = object_job(&mut ed).unwrap();
    let doc = ed.view(v).unwrap().doc();
    ed.set_language(doc, Some("toml")).unwrap();
    ed.set_language(doc, Some("rust")).unwrap();
    ed.take_requests();
    let before = ed.selection(v).cloned();
    ed.syntax_done(answer(&job, &q, vec![Some((0, 9))], false));
    assert_eq!(ed.selection(v), before.as_ref(), "a new syntax session");
}
