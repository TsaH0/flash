//! The Stage 13 gate prototype (plan Task 7): operator-pending `d`/`c`/`y`
//! with `w`/`e`/`b`, a count and `.`, written in Luau
//! (`bench/plugins/operator.luau`), against Dragon's own select-then-act.

use dragon_core::trace::{
    DEFAULT_MAX_LINE, TRACE_VERSION, TraceEntry, TraceHeader, TraceReader, TraceSource, TraceWriter,
};
use dragon_core::{Editor, Event, ModeId, Range, Selection, Text, ViewId, parse_sequence};
use proptest::prelude::*;

use super::*;

const OPERATOR: &str = include_str!("../../../bench/plugins/operator.luau");

fn editor(text: &str, at: usize) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 24);
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::single(Range::new(at, at + 1)))
        .unwrap();
    (ed, view)
}

fn with_operator(text: &str, at: usize) -> (Editor, ViewId, Host) {
    let (mut ed, view) = editor(text, at);
    let mut host = Host::new(Limits::default()).unwrap();
    host.load(&mut ed, "operator", OPERATOR).unwrap();
    (ed, view, host)
}

fn press(ed: &mut Editor, keys: &str) {
    for k in parse_sequence(keys).unwrap() {
        ed.handle(&Event::Key(k));
    }
}

/// What a comparison looks at: text, selection, mode, register `"`.
type State = (String, Vec<(usize, usize)>, ModeId, Option<Vec<String>>);

fn state(ed: &Editor, v: ViewId) -> State {
    let doc = ed.view_document(v).unwrap().1;
    let sel = ed.selection(v).unwrap();
    (
        doc.text().to_string(),
        sel.ranges()
            .iter()
            .map(|r| (r.anchor(), r.head()))
            .collect(),
        ed.view(v).unwrap().mode(),
        ed.read_register('"', v).ok(),
    )
}

const CASES: &[(&str, usize)] = &[
    ("one two three\n", 0),
    ("one two three\n", 5),
    ("foo.bar(baz, qux);\n", 0),
    ("foo.bar(baz, qux);\n", 3),
    ("end of line\nnext line\n", 8),
    ("last word", 5),
    ("crlf words\r\nnext\r\n", 0),
    ("  indented  words  \n", 0),
    ("a b c d e f g\n", 0),
];

#[test]
fn luau_dw_matches_native_w_then_d() {
    for &(text, at) in CASES {
        for (luau, native) in [
            ("d w", "w d"),
            ("d e", "e d"),
            ("d b", "b d"),
            ("2 d w", "2 w d"),
            ("3 d e", "3 e d"),
            ("y w", "w y"),
            ("c w", "w c"),
        ] {
            let (mut a, va, host) = with_operator(text, at);
            press(&mut a, luau);
            let (mut b, vb) = editor(text, at);
            press(&mut b, native);
            assert_eq!(
                state(&a, va),
                state(&b, vb),
                "{luau:?} against {native:?} on {text:?} at {at}"
            );
            assert_eq!(host.take_error(), None);
        }
    }
}

#[test]
fn an_operator_waits_for_its_motion_and_esc_cancels_it() {
    let (mut ed, v, _host) = with_operator("one two\n", 0);
    press(&mut ed, "d");
    assert_eq!(
        ed.modes().info(ed.view(v).unwrap().mode()).unwrap().name,
        "operator"
    );
    press(&mut ed, "esc");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::NORMAL);
    assert_eq!(state(&ed, v).0, "one two\n", "nothing deleted");
    press(&mut ed, "w");
    assert_eq!(state(&ed, v).0, "one two\n", "w moves again");
}

proptest! {
    // `PROPTEST_CASES` sets the count (200 by default here; 1000 at the gate).
    #![proptest_config(ProptestConfig {
        cases: std::env::var("PROPTEST_CASES").ok().and_then(|n| n.parse().ok()).unwrap_or(200),
        ..ProptestConfig::default()
    })]
    #[test]
    fn dot_repeats_the_last_operator_exactly(
        text in "[ab ,.\\n]{1,60}",
        at in 0usize..60,
        op in prop::sample::select(vec!["d", "y"]),
        motion in prop::sample::select(vec!["w", "e", "b"]),
        count in prop::sample::select(vec!["", "2 ", "3 "]),
    ) {
        let at = at.min(text.len().saturating_sub(1));
        prop_assume!(text.is_char_boundary(at) && text.is_char_boundary(at + 1));
        let once = format!("{count}{op} {motion}");
        let (mut a, va, _ha) = with_operator(&text, at);
        press(&mut a, &format!("{once} ."));
        let (mut b, vb, _hb) = with_operator(&text, at);
        press(&mut b, &format!("{once} {once}"));
        prop_assert_eq!(state(&a, va), state(&b, vb));
    }
}

#[test]
fn a_trace_recorded_with_the_plugin_replays_identically() {
    let text = "one two three four five six\nseven eight nine\n";
    let keys = "2 d w . w y w e d b c w X Y esc 3 . d e";
    // Record: a header for the document, then each key as it is handled.
    let doc = Text::from(text);
    let header = TraceHeader {
        dragon_trace: TRACE_VERSION,
        document: TraceSource::Fixture("operator".into()),
        len: text.len() as u64,
        hash: dragon_core::trace::content_hash(&doc),
        size: (80, 24),
        cursor: 0,
        config: None,
        init: None,
    };
    let mut recorded = Vec::new();
    let live = {
        let (mut ed, v) = dragon_core::trace::start(&header, doc.clone()).unwrap();
        let mut host = Host::new(Limits::default()).unwrap();
        host.load(&mut ed, "operator", OPERATOR).unwrap();
        let mut writer = TraceWriter::new(&mut recorded, &header).unwrap();
        for (i, k) in parse_sequence(keys).unwrap().into_iter().enumerate() {
            let entry = TraceEntry {
                t_ns: i as u64 * 1_000_000,
                event: Event::Key(k),
            };
            ed.handle_at(&entry.event, dragon_core::Timestamp::from_nanos(entry.t_ns));
            writer.write(&entry).unwrap();
        }
        drop(writer);
        state(&ed, v)
    };
    // Replay into a fresh editor and VM.
    let reader = TraceReader::new(recorded.as_slice(), DEFAULT_MAX_LINE).unwrap();
    let (mut ed, v) = dragon_core::trace::start(reader.header(), doc).unwrap();
    let mut host = Host::new(Limits::default()).unwrap();
    host.load(&mut ed, "operator", OPERATOR).unwrap();
    for entry in reader {
        let entry = entry.unwrap();
        ed.handle_at(&entry.event, dragon_core::Timestamp::from_nanos(entry.t_ns));
    }
    assert_eq!(state(&ed, v), live);
    assert_ne!(live.0, text, "the keys changed the text");
}
