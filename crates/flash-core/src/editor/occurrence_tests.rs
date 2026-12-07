//! The cursor word's occurrences (`cursor-word`, owner request
//! 2026-11-29): shown after a rest in normal mode, hidden by any move, edit
//! or mode change, and nothing at all when the option is off.

use super::*;
use crate::Selection;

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

fn editor(text: &str) -> (Editor, ViewId) {
    let mut ed = Editor::new(80, 10);
    let doc = ed.open(Text::from(text), None);
    let view = ed.open_view(doc).unwrap();
    ed.set_selection(view, Selection::point(0)).unwrap();
    (ed, view)
}

fn pattern(ed: &Editor) -> Option<&str> {
    ed.cursor_occurrences().map(|m| m.pattern())
}

#[test]
fn the_word_shows_after_the_pause_and_stays_while_the_cursor_rests() {
    let (mut ed, _) = editor("foo bar\nfoo.x foobar\n");
    // `l` moves onto `o` of `foo`: the pause starts.
    key_at(&mut ed, "l", ms(1_000));
    assert_eq!(pattern(&ed), None, "not on the key path");
    let due = ed.deadline().expect("the pause wakes the loop");
    assert_eq!(due, ms(1_000).saturating_add(occurrence::DELAY));
    assert!(!ed.tick_at(ms(1_008)).needs_redraw(), "too early");
    assert_eq!(pattern(&ed), None);
    assert!(ed.tick_at(due).needs_redraw());
    assert_eq!(pattern(&ed), Some(r"\bfoo\b"));
    // Nothing more is due, and it stays.
    assert_eq!(ed.deadline(), None);
    ed.tick_at(ms(60_000));
    assert_eq!(pattern(&ed), Some(r"\bfoo\b"));
}

#[test]
fn a_move_an_edit_or_insert_mode_hides_it_at_once() {
    let (mut ed, view) = editor("foo foo\n");
    let shown = |ed: &mut Editor, at| {
        key_at(ed, "l", at);
        ed.tick_at(at.saturating_add(occurrence::DELAY));
        assert!(ed.cursor_occurrences().is_some());
    };
    shown(&mut ed, ms(0));
    key_at(&mut ed, "w", ms(1_000));
    assert_eq!(pattern(&ed), None, "moved");

    shown(&mut ed, ms(2_000));
    key_at(&mut ed, "i", ms(3_000));
    assert_eq!(pattern(&ed), None, "insert mode");
    assert_eq!(ed.deadline(), None, "no pause in insert mode");
    key_at(&mut ed, "esc", ms(3_100));

    shown(&mut ed, ms(4_000));
    // An edit through the API, not a key: the revision check hides it.
    let doc = ed.view(view).unwrap().doc();
    let len = ed.document(doc).unwrap().text().byte_len();
    let c = crate::ChangeSet::from_edits(len, [(len..len, "x")]).unwrap();
    ed.commit(view, crate::Transaction::new(c, None)).unwrap();
    assert_eq!(pattern(&ed), None, "edited");
}

#[test]
fn not_on_a_word_nothing_shows() {
    let (mut ed, view) = editor("a  -- b\n");
    ed.set_selection(view, Selection::point(1)).unwrap();
    key_at(&mut ed, "l", ms(0));
    ed.tick_at(ms(10_000));
    assert_eq!(pattern(&ed), None, "on a space");
    key_at(&mut ed, "l", ms(10_000));
    ed.tick_at(ms(20_000));
    assert_eq!(pattern(&ed), None, "on punctuation");
}

#[test]
fn the_word_is_escaped_and_long_words_are_skipped() {
    let (mut ed, _) = editor("é_1 x\n");
    key_at(&mut ed, "l", ms(0));
    ed.tick_at(ms(1_000));
    assert_eq!(pattern(&ed), Some(r"\bé_1\b"));

    let long = "w".repeat(200);
    let (mut ed, _) = editor(&format!("{long} {long}\n"));
    key_at(&mut ed, "l", ms(0));
    ed.tick_at(ms(1_000));
    assert_eq!(pattern(&ed), None, "longer than 128 bytes");
}

#[test]
fn off_nothing_is_scheduled() {
    let (mut ed, _) = editor("foo foo\n");
    ed.set_option(
        Scope::Global,
        OptionId::CURSOR_WORD,
        OptionValue::Bool(false),
    )
    .unwrap();
    key_at(&mut ed, "l", ms(0));
    assert_eq!(ed.deadline(), None);
    ed.tick_at(ms(1_000));
    assert_eq!(pattern(&ed), None);
}

#[test]
fn moving_within_the_same_word_keeps_occurrences_without_flicker() {
    let (mut ed, _) = editor("foobar bar foobar\n");
    key_at(&mut ed, "l", ms(1_000));
    ed.tick_at(ms(1_000).saturating_add(occurrence::DELAY));
    assert_eq!(pattern(&ed), Some(r"\bfoobar\b"));
    // Moving right inside the same word keeps it active immediately.
    key_at(&mut ed, "l", ms(1_100));
    assert_eq!(pattern(&ed), Some(r"\bfoobar\b"));
    assert_eq!(ed.deadline(), None);
}
