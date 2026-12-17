//! Excerpts ([`super::excerpts`]): numbers and colours from other
//! documents, followed through edits on both sides.

use super::*;
use crate::syntax::{LanguageInfo, Span, SyntaxDone, SyntaxJob};

const SOURCE: &str = "let a;\nlet b;\nlet c;\nlet d;\n";
const BUFFER: &str = "# main.rs\nlet b;\nlet c;\n# other\nx\n";

/// `SOURCE` open as Rust, and `BUFFER`: its lines 1 and 2 are the source's,
/// line 4 is line 99 of a file not open.
fn session() -> (Editor, DocumentId, DocumentId, ViewId) {
    let mut ed = Editor::new(80, 24);
    let rust = LanguageInfo {
        name: "rust".into(),
        extensions: vec!["rs".into()],
        first_lines: vec![],
    };
    ed.register_language(rust, Owner::BUILTIN).unwrap();
    ed.load_config("test", Some("[options]\nline-numbers = \"absolute\"\n"));
    let source = ed.open(Text::from(SOURCE), Some("main.rs".into()));
    let spec = ScratchSpec {
        name: "excerpts".into(),
        text: Text::from(BUFFER),
        language: None,
        read_only: false,
        listed: true,
    };
    let buffer = ed.open_scratch(Owner::CONFIG, spec).unwrap();
    let view = ed.open_view(buffer).unwrap();
    ed.set_excerpts(Owner::CONFIG, buffer, &specs(source))
        .unwrap();
    (ed, source, buffer, view)
}

fn specs(source: DocumentId) -> [ExcerptSpec; 2] {
    [
        ExcerptSpec {
            line: 1,
            count: 2,
            source: Some(source),
            source_line: 1,
        },
        ExcerptSpec {
            line: 4,
            count: 1,
            source: None,
            source_line: 98,
        },
    ]
}

/// The highlight job queued for `doc`.
fn job(ed: &mut Editor, doc: DocumentId) -> SyntaxJob {
    ed.take_requests()
        .into_iter()
        .find_map(|r| match r {
            Request::Syntax(job) if job.doc == doc => Some(job),
            _ => None,
        })
        .expect("a highlight job")
}

/// The worker's answer: every `let` of `text` is a keyword.
fn answer(ed: &mut Editor, job: &SyntaxJob, text: &str) {
    let span = |(start, word): (usize, &str)| Span {
        start,
        end: start + word.len(),
        capture: 0,
    };
    ed.syntax_done(SyntaxDone {
        doc: job.doc,
        job: job.job,
        revision: job.revision,
        language: job.language.clone(),
        windows: job.windows.clone(),
        spans: text.match_indices("let").map(span).collect(),
        captures: std::sync::Arc::from(vec!["keyword".to_owned()]),
        objects: None,
        error: None,
    });
}

fn edit(ed: &mut Editor, view: ViewId, at: usize, deleted: usize, put: &str) {
    ed.apply_edits(view, vec![(at..at + deleted, put.into())], None, false)
        .unwrap();
}

/// The text of `doc`'s highlighted spans.
fn colored(ed: &Editor, doc: DocumentId) -> Vec<(usize, String)> {
    let d = ed.document(doc).unwrap();
    let text = d.text().to_string();
    d.syntax_spans(0..text.len())
        .iter()
        .map(|s| (s.start, text[s.start..s.end].to_owned()))
        .collect()
}

fn numbers(ed: &Editor, view: ViewId, lines: usize) -> Vec<Option<usize>> {
    (0..lines)
        .map(|l| ed.row_label(view, l, 0).map(|l| l.number))
        .collect()
}

#[test]
fn lines_are_numbered_as_in_their_file() {
    let (ed, _, _, view) = session();
    let want = [None, Some(2), Some(3), None, Some(99)];
    assert_eq!(numbers(&ed, view, 5), want);
}

/// The source is on no view: its excerpts are what its highlights cover.
#[test]
fn an_excerpt_takes_its_sources_colors() {
    let (mut ed, source, buffer, _) = session();
    assert_eq!(colored(&ed, buffer), []);
    let job = job(&mut ed, source);
    assert!(
        job.windows
            .iter()
            .any(|w| w.contains(&7) && w.contains(&20))
    );
    answer(&mut ed, &job, SOURCE);
    let let_at = |at| (at, "let".to_owned());
    assert_eq!(colored(&ed, buffer), [let_at(10), let_at(17)]);
    // One set when the source has colours already takes them at once.
    ed.set_excerpts(Owner::CONFIG, buffer, &specs(source)[..1])
        .unwrap();
    assert_eq!(colored(&ed, buffer), [let_at(10), let_at(17)]);
}

#[test]
fn excerpts_follow_edits_on_both_sides() {
    let (mut ed, source, buffer, view) = session();
    let first = job(&mut ed, source);
    answer(&mut ed, &first, SOURCE);

    // A line more in the first excerpt: the lines below move, and the
    // colours with them.
    edit(&mut ed, view, 10, 0, "new\n");
    let want = [None, Some(2), Some(3), Some(4), None, Some(99)];
    assert_eq!(numbers(&ed, view, 6), want);
    let let_at = |at| (at, "let".to_owned());
    assert_eq!(colored(&ed, buffer), [let_at(14), let_at(21)]);

    // Two lines more above it in the source: it is further down the file.
    let shown = ed.open_view(source).unwrap();
    edit(&mut ed, shown, 0, 0, "//\n//\n");
    let places: Vec<_> = ed
        .excerpts(buffer)
        .iter()
        .map(|e| (e.line, e.count, e.source_line))
        .collect();
    assert_eq!(places, [(1, 3, 3), (5, 1, 98)]);

    // The edited excerpt is not the source's text: new highlights leave its
    // colours as they are.
    let again = job(&mut ed, source);
    answer(&mut ed, &again, &format!("//\n//\n{SOURCE}"));
    assert_eq!(colored(&ed, buffer), [let_at(14), let_at(21)]);
}

#[test]
fn an_emptied_excerpt_keeps_its_place() {
    let (mut ed, _, buffer, view) = session();
    edit(&mut ed, view, 10, 14, "");
    let e = ed.excerpts(buffer)[0].clone();
    assert_eq!((e.line, e.count, e.source_line), (1, 0, 1));
    assert_eq!(numbers(&ed, view, 3), [None, None, Some(99)]);
    edit(&mut ed, view, 10, 0, "let z;\n");
    let want = [None, Some(2), None, Some(99)];
    assert_eq!(numbers(&ed, view, 4), want);
}

#[test]
fn a_closed_source_leaves_the_numbers() {
    let (mut ed, source, buffer, view) = session();
    ed.close_document(source).unwrap();
    assert_eq!(ed.excerpts(buffer).len(), 2);
    assert_eq!(numbers(&ed, view, 3), [None, Some(2), Some(3)]);
}

#[test]
fn a_new_text_has_no_excerpts() {
    let (mut ed, _, buffer, _) = session();
    ed.replace_scratch_text(Owner::CONFIG, buffer, "a\nb\n")
        .unwrap();
    assert_eq!(ed.excerpts(buffer), []);
}

#[test]
fn excerpts_outside_the_buffer_or_out_of_order_are_refused() {
    let (mut ed, source, buffer, _) = session();
    let before = ed.excerpts(buffer).to_vec();
    let at = |line, count| ExcerptSpec {
        line,
        count,
        source: None,
        source_line: 0,
    };
    for (bad, line) in [
        (vec![at(9, 1)], 9),
        (vec![at(1, 99)], 1),
        (vec![at(1, usize::MAX)], 1),
        (vec![at(1, 2), at(2, 1)], 2),
        (vec![at(3, 1), at(1, 1)], 1),
    ] {
        let got = ed.set_excerpts(Owner::CONFIG, buffer, &bad);
        assert_eq!(
            got.err(),
            Some(EditorError::InvalidExcerpt(line)),
            "{bad:?}"
        );
    }
    // Only its owner's buffer.
    let other = ed.set_excerpts(Owner::CONFIG, source, &[]);
    assert_eq!(other.err(), Some(EditorError::NoSuchDocument(source)));
    assert_eq!(ed.excerpts(buffer), before);
}
