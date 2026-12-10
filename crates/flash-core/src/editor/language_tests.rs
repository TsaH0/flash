//! ADR-021: semantic tokens, folding ranges and linked editing through
//! the editor (no transport: requests in, replies built by hand).

use std::sync::Arc;

use super::lsp_calls_tests::{calls, reply};
use super::lsp_tests::{attached_editor, commit_insert, key};
use super::*;
use crate::document::Timestamp;
use crate::lsp::{
    Call, CallKind, FoldingRange, LinkedRanges, ReplyBody, ReplyOutcome, SemanticLegend,
    SemanticToken, ServerFeatures,
};
use crate::semantic::SemanticSource;
use crate::{Range, Selection};

fn legend() -> Arc<SemanticLegend> {
    Arc::new(SemanticLegend {
        types: ["function", "method", "variable", "parameter", "keyword"]
            .map(String::from)
            .to_vec(),
        modifiers: ["readonly", "deprecated", "defaultLibrary"]
            .map(String::from)
            .to_vec(),
    })
}

fn features(linked: bool) -> ServerFeatures {
    ServerFeatures {
        semantic_tokens: Some(legend()),
        semantic_delta: true,
        folding_ranges: true,
        linked_editing: linked,
    }
}

fn ms(n: u64) -> Timestamp {
    Timestamp::from_nanos(n * 1_000_000)
}

fn cx(view: ViewId) -> Context<'static> {
    Context {
        view: Some(view),
        count: None,
        arg: None,
    }
}

/// The calls of `kind` queued.
fn of_kind(calls: &[Call], kind: &CallKind) -> Vec<Call> {
    calls.iter().filter(|c| c.kind == *kind).cloned().collect()
}

fn token(start: usize, end: usize, ty: u32, modifiers: u32) -> SemanticToken {
    SemanticToken {
        start,
        end,
        ty,
        modifiers,
    }
}

/// The drawn spans: their text and scope names.
fn drawn(ed: &Editor, doc: DocumentId) -> Vec<(String, String, Option<String>)> {
    let d = ed.document(doc).unwrap();
    d.semantic()
        .spans()
        .iter()
        .map(|s| {
            (
                d.text().slice(s.start..s.end).unwrap().to_string(),
                ed.scope_name(s.scope).unwrap().to_owned(),
                s.modifier.map(|m| ed.scope_name(m).unwrap().to_owned()),
            )
        })
        .collect()
}

#[test]
fn the_server_is_asked_once_it_offers_then_after_typing_pauses() {
    let (mut ed, doc, view) = attached_editor("fn main() {\n}\n");
    assert_eq!(ed.deadline(), None);
    ed.lsp_features(doc, 7, features(false));
    let due = ed.deadline().expect("asked at once");
    ed.tick_at(due);
    let asked = calls(&mut ed);
    assert_eq!(of_kind(&asked, &CallKind::SemanticTokens).len(), 1);
    assert_eq!(of_kind(&asked, &CallKind::FoldingRanges).len(), 1);
    // Nothing changed: nothing asked again.
    ed.tick_at(ms(1_000));
    assert!(calls(&mut ed).is_empty());
    // Typing schedules them after the pause.
    ed.tick_at(ms(2_000));
    commit_insert(&mut ed, view, 0, "x");
    assert!(calls(&mut ed).is_empty(), "not before the pause");
    assert_eq!(ed.deadline(), Some(ms(2_000).saturating_add(REFRESH_DELAY)));
    ed.tick_at(ms(2_100));
    assert!(calls(&mut ed).is_empty());
    ed.tick_at(ms(2_150));
    let asked = calls(&mut ed);
    assert_eq!(asked.len(), 2, "{asked:?}");
    let revision = ed.document(doc).unwrap().revision();
    assert!(asked.iter().all(|c| c.revision == revision));
    // A new session forgets the features until its server says them.
    ed.lsp_attached(doc, 8);
    commit_insert(&mut ed, view, 0, "y");
    assert!(calls(&mut ed).is_empty());
    assert_eq!(ed.deadline(), None);
}

#[test]
fn semantic_tokens_layer_over_syntax_and_follow_edits() {
    let text = "fn run(a: u8) { a.len(); }\n";
    let (mut ed, doc, view) = attached_editor(text);
    ed.lsp_features(doc, 7, features(false));
    ed.tick_at(ms(10));
    let call = of_kind(&calls(&mut ed), &CallKind::SemanticTokens).remove(0);
    // An edit before the answer: it is mapped forward, not dropped.
    commit_insert(&mut ed, view, 0, "// x\n");
    let tokens = [
        token(3, 6, 0, 0),       // run: function
        token(7, 8, 3, 0b001),   // a: parameter, readonly
        token(16, 17, 3, 0),     // a: parameter
        token(18, 21, 1, 0b110), // len: method, deprecated, defaultLibrary
        token(30, 31, 9, 0),     // past the text: dropped by the client
    ];
    let body = ReplyBody::SemanticTokens {
        legend: legend(),
        tokens: tokens[..4].to_vec(),
    };
    let (fx, outcome) = ed.lsp_reply_outcome(reply(&call, body));
    assert_eq!(outcome, ReplyOutcome::Used);
    assert!(fx.syntax, "redrawn");
    let s = |a: &str, b: &str, m: Option<&str>| (a.to_owned(), b.to_owned(), m.map(str::to_owned));
    assert_eq!(
        drawn(&ed, doc),
        [
            s("run", "syntax.function", None),
            s("a", "syntax.variable.parameter.readonly", None),
            s("a", "syntax.variable.parameter", None),
            s(
                "len",
                "syntax.function.method.builtin",
                Some("syntax.deprecated")
            ),
        ]
    );
    // The theme falls back by prefix: a method is drawn as a function,
    // a readonly parameter as a parameter; deprecated is struck through.
    let spans = ed.document(doc).unwrap().semantic().spans();
    let function = ed.scope("syntax.function");
    let parameter = ed.scope("syntax.variable.parameter");
    assert_eq!(ed.scope_style(spans[3].scope), ed.scope_style(function));
    assert_eq!(ed.scope_style(spans[1].scope), ed.scope_style(parameter));
    let deprecated = ed.scope_style(spans[3].modifier.unwrap());
    assert!(
        deprecated
            .attributes
            .contains(crate::theme::Attributes::STRIKE)
    );
    // Typing at a span's end stays outside it; text before shifts it.
    let run_end = text.find("run").unwrap() + 5 + 3;
    commit_insert(&mut ed, view, run_end, "s");
    commit_insert(&mut ed, view, 0, "\n");
    assert_eq!(drawn(&ed, doc)[0], s("run", "syntax.function", None));
    // Another session's answer, or a later attachment's, is stale.
    let mut late = reply(
        &call,
        ReplyBody::SemanticTokens {
            legend: legend(),
            tokens: Vec::new(),
        },
    );
    late.session = 8;
    assert_eq!(ed.lsp_reply_outcome(late).1, ReplyOutcome::Stale);
    assert_eq!(drawn(&ed, doc).len(), 4);
    // The session ending takes them away.
    let fx = ed.lsp_stopped(doc, 7);
    assert!(fx.syntax);
    assert!(ed.document(doc).unwrap().semantic().is_empty());
}

#[test]
fn folding_ranges_close_open_and_toggle_with_their_collapsed_text() {
    let text = "fn a() {\n    1;\n    2;\n}\n// one\n// two\n";
    let (mut ed, doc, view) = attached_editor(text);
    ed.lsp_features(doc, 7, features(false));
    ed.tick_at(ms(10));
    let call = of_kind(&calls(&mut ed), &CallKind::FoldingRanges).remove(0);
    let body = ReplyBody::FoldingRanges(vec![
        FoldingRange {
            start: 8,
            end: 22,
            kind: None,
            collapsed_text: Some("{…}".into()),
        },
        FoldingRange {
            start: 31,
            end: 38,
            kind: Some("comment".into()),
            collapsed_text: None,
        },
    ]);
    assert_eq!(
        ed.lsp_reply_outcome(reply(&call, body)).1,
        ReplyOutcome::Used
    );
    let folds = |ed: &Editor| -> Vec<(usize, usize, bool, String)> {
        let d = ed.document(doc).unwrap();
        d.display()
            .folds()
            .iter()
            .map(|f| {
                (
                    f.range.start,
                    f.range.end,
                    f.collapsed,
                    f.placeholder.text.to_string(),
                )
            })
            .collect()
    };
    // Close at the cursor (line 0): the range becomes a collapsed fold
    // showing its collapsed text.
    ed.run_named("fold-close", &cx(view));
    assert_eq!(folds(&ed), [(8, 22, true, " {…} ".to_owned())]);
    let d = ed.document(doc).unwrap();
    assert!(d.display().lines().is_hidden(1) && d.display().lines().is_hidden(2));
    assert_eq!(
        d.display().lines().fold_head(0).unwrap().1.text.as_str(),
        " {…} "
    );
    // Open: the fold goes (the range stays a candidate).
    ed.run_named("fold-open", &cx(view));
    assert!(folds(&ed).is_empty());
    ed.run_named("fold-toggle", &cx(view));
    assert_eq!(folds(&ed).len(), 1);
    ed.run_named("fold-toggle", &cx(view));
    assert!(folds(&ed).is_empty());
    // All of them, then none; a range without text shows the default.
    ed.run_named("fold-close-all", &cx(view));
    assert_eq!(
        folds(&ed),
        [
            (8, 22, true, " {…} ".to_owned()),
            (31, 38, true, crate::display::FOLD_PLACEHOLDER.to_owned()),
        ]
    );
    ed.run_named("fold-open-all", &cx(view));
    assert!(folds(&ed).is_empty());
    // Toggling all: none collapsed, so all close; then all open.
    ed.run_named("fold-toggle-all", &cx(view));
    assert_eq!(folds(&ed).len(), 2);
    ed.run_named("fold-toggle-all", &cx(view));
    assert!(folds(&ed).is_empty());
    // A user's own fold is opened, not removed; ranges follow edits.
    ed.set_selection(view, Selection::single(Range::new(0, 20)))
        .unwrap();
    ed.run_named("fold-selection", &cx(view));
    ed.run_named("fold-open", &cx(view));
    assert_eq!(
        folds(&ed),
        [(0, 22, false, crate::display::FOLD_PLACEHOLDER.to_owned())]
    );
    commit_insert(&mut ed, view, 0, "\n");
    let d = ed.document(doc).unwrap();
    let ranges: Vec<(usize, usize)> = d
        .fold_ranges()
        .iter()
        .map(|(_, r)| (r.start, r.end))
        .collect();
    assert_eq!(ranges, [(9, 23), (32, 39)]);
    // An editor with no folds anywhere says so.
    let fx = ed.run_named("fold-close", &cx(view));
    assert!(fx.message || !folds(&ed).is_empty());
}

/// Puts `view` in insert mode with its cursor at `at`.
fn insert_at(ed: &mut Editor, view: ViewId, at: usize) {
    ed.set_selection(view, Selection::point(at)).unwrap();
    ed.handle(&key('i'));
    assert_eq!(ed.view(view).unwrap().mode(), ModeId::INSERT);
}

#[test]
fn typing_in_a_linked_range_mirrors_it_and_late_answers_change_nothing() {
    let (mut ed, doc, view) = attached_editor("<div>x</div>\n");
    ed.lsp_features(doc, 7, features(true));
    calls(&mut ed);
    insert_at(&mut ed, view, 4);
    ed.handle(&key('v'));
    let text = |ed: &Editor| ed.document(doc).unwrap().text().to_string();
    assert_eq!(text(&ed), "<divv>x</div>\n");
    let call = of_kind(&calls(&mut ed), &CallKind::LinkedEditing).remove(0);
    assert_eq!(call.offset, 5);
    let linked = |ranges: Vec<(usize, usize)>| {
        ReplyBody::LinkedEditing(LinkedRanges {
            ranges,
            word_pattern: Some("[a-z]+".into()),
        })
    };
    // Text typed before the answer (here without a key, so no newer call
    // replaces this one): the mirror takes it too.
    commit_insert(&mut ed, view, 5, "w");
    let (fx, outcome) = ed.lsp_reply_outcome(reply(&call, linked(vec![(1, 5), (9, 12)])));
    assert_eq!(outcome, ReplyOutcome::Used);
    assert!(fx.text);
    assert_eq!(text(&ed), "<divvw>x</divvw>\n");
    assert_eq!(
        ed.cursor_position(view),
        Some(6),
        "the cursor stays after what it typed"
    );
    // A key's answer that comes after the other range changed: refused
    // whole, nothing written over the newer text.
    ed.handle(&key('a'));
    let late = of_kind(&calls(&mut ed), &CallKind::LinkedEditing).remove(0);
    commit_insert(&mut ed, view, 15, "q");
    assert_eq!(text(&ed), "<divvwa>x</divvqw>\n");
    let (_, outcome) = ed.lsp_reply_outcome(reply(&late, linked(vec![(1, 7), (11, 16)])));
    assert_eq!(outcome, ReplyOutcome::Stale);
    assert_eq!(text(&ed), "<divvwa>x</divvqw>\n");
    // A space does not match the word pattern: not mirrored.
    ed.handle(&key(' '));
    let call = of_kind(&calls(&mut ed), &CallKind::LinkedEditing).remove(0);
    let (_, outcome) = ed.lsp_reply_outcome(reply(&call, linked(vec![(1, 8), (11, 17)])));
    assert_eq!(outcome, ReplyOutcome::Empty);
    assert_eq!(text(&ed), "<divvwa >x</divvqw>\n");
}

#[test]
fn a_plugins_spans_and_ranges_are_its_own_and_go_with_it() {
    let (mut ed, doc, view) = attached_editor("let a = b;\n");
    let p = ed.new_owner("p").unwrap();
    let revision = ed.document(doc).unwrap().revision();
    commit_insert(&mut ed, view, 0, "  ");
    let spans = vec![
        PluginSpan {
            start: 4,
            end: 5,
            ty: "variable".into(),
            modifiers: vec!["mutable".into()],
        },
        PluginSpan {
            start: 8,
            end: 9,
            ty: "lifetime".into(),
            modifiers: vec!["unsafe".into()],
        },
    ];
    // Offsets at the revision before the edit: mapped.
    assert_eq!(ed.set_semantic_spans(doc, p, Some(revision), spans), Ok(2));
    let got = drawn(&ed, doc);
    assert_eq!(got[0].0, "a");
    assert_eq!(got[0].1, "syntax.variable.mutable");
    assert_eq!(got[1].1, "syntax.lifetime");
    assert_eq!(got[1].2.as_deref(), Some("syntax.unsafe"));
    assert_eq!(
        ed.set_semantic_spans(
            doc,
            p,
            None,
            vec![PluginSpan {
                start: 3,
                end: 99,
                ty: "type".into(),
                modifiers: vec![],
            }]
        ),
        Err(LanguageError::InvalidRange(3, 99))
    );
    let ranges = vec![crate::semantic::FoldRange {
        start: 0,
        end: 5,
        text: Some("…".into()),
    }];
    assert_eq!(ed.set_fold_ranges(doc, p, None, ranges), Ok(1));
    ed.remove_owner(p);
    let d = ed.document(doc).unwrap();
    assert!(d.semantic().source(SemanticSource::Plugin(p)).is_none());
    assert!(d.fold_ranges().is_empty());
}
