//! Stage 11b-2 T4: jump labels (`g w`, select `g w`, `ret`), as Helix
//! 25.07.1's `jump_to_word` and `jump_to_label` (`commands.rs.txt:6632-6830`).

use super::labels::{FIND_LABEL_ALPHABET, JUMP_LABEL_ALPHABET, label_letters};
use super::test_keys::{covers, press};
use super::*;
use crate::{Range, Selection};

fn editor(s: &str, w: u16, h: u16) -> (Editor, ViewId) {
    let mut ed = Editor::new(w, h);
    let doc = ed.open(Text::from(s), None);
    let view = ed.open_view(doc).unwrap();
    (ed, view)
}

fn text(ed: &Editor, v: ViewId) -> String {
    ed.view_document(v).unwrap().1.text().to_string()
}

fn at(ed: &mut Editor, v: ViewId, a: usize, h: usize) {
    ed.set_selection(v, Selection::single(Range::new(a, h)))
        .unwrap();
}

fn targets(ed: &Editor, v: ViewId) -> Vec<String> {
    let t = text(ed, v);
    ed.jump_labels()
        .expect("labels shown")
        .targets
        .iter()
        .map(|r| t[r.start()..r.end()].to_owned())
        .collect()
}

fn selection(ed: &Editor, v: ViewId) -> Vec<(usize, usize)> {
    ed.selection(v)
        .unwrap()
        .ranges()
        .iter()
        .map(|r| (r.anchor(), r.head()))
        .collect()
}

#[test]
fn candidates_alternate_forward_and_back() {
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 7);
    press(&mut ed, "g w");
    assert_eq!(
        targets(&ed, v),
        ["dd", "bb", "ee", "aa"],
        "the cursor's word skipped"
    );
    // One-grapheme words and punctuation runs are not candidates.
    let (mut ed, v) = editor("a bb , cc ;; d", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    assert_eq!(targets(&ed, v), ["bb", "cc"]);
}

#[test]
fn letters_and_the_limit() {
    assert_eq!(JUMP_LABEL_ALPHABET.len(), 26);
    assert_eq!(label_letters(0), ('a', 'a'));
    assert_eq!(label_letters(25), ('a', 'z'));
    assert_eq!(label_letters(26), ('b', 'a'));
    assert_eq!(label_letters(675), ('z', 'z'));
    // 700 words on screen: 70 lines of ten.
    let (mut ed, v) = editor(&format!("{}\n", "ab ".repeat(10)).repeat(70), 200, 200);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    assert_eq!(ed.jump_labels().unwrap().targets.len(), 26 * 26);
    // The cells to draw: each target's two letters over its first two
    // graphemes, in offset order.
    let (mut ed, v) = editor("aa bb cc", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    let cells = ed
        .jump_labels()
        .unwrap()
        .cells(ed.view_document(v).unwrap().1.text());
    assert_eq!(cells, [(3, 'a'), (4, 'a'), (6, 'a'), (7, 'b')]);
}

#[test]
fn two_letters_jump() {
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 7);
    press(&mut ed, "g w a b");
    assert_eq!(selection(&ed, v), [(3, 5)], "the second target, forward");
    assert!(ed.jump_labels().is_none());
    assert!(!ed.awaiting_input());
    assert_eq!(ed.jump_count(v), 0, "no jumplist push (Helix 25.07.1)");
    // `ret` in normal mode is the same (owner).
    at(&mut ed, v, 6, 7);
    press(&mut ed, "ret a a");
    assert_eq!(selection(&ed, v), [(9, 11)]);
    covers(&ed, &["normal g w", "normal ret"]);
}

#[test]
fn select_mode_keeps_the_anchor_side() {
    // A target after the selection: from the selection's start.
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 8);
    press(&mut ed, "v g w a a");
    assert_eq!(selection(&ed, v), [(6, 11)], "dd, extended from cc's start");
    assert_eq!(ed.view(v).unwrap().mode(), ModeId::EXTEND);
    // A target before it: from the selection's end.
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 8);
    press(&mut ed, "v g w a b");
    assert_eq!(
        selection(&ed, v),
        [(8, 3)],
        "bb, extended back from cc's end"
    );
    covers(&ed, &["select g w"]);
}

#[test]
fn other_keys_cancel_and_clear() {
    for keys in ["A-a", "1", "esc", "z z"] {
        let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
        at(&mut ed, v, 6, 7);
        press(&mut ed, "g w");
        assert!(ed.jump_labels().is_some());
        press(&mut ed, keys);
        assert!(ed.jump_labels().is_none(), "{keys}");
        assert_eq!(selection(&ed, v)[0].0, 6, "{keys}: unchanged");
    }
    // A first letter past the labels (Helix: `outer > labels.len()`).
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 7);
    press(&mut ed, "g w z");
    assert!(ed.jump_labels().is_none());
    assert!(!ed.awaiting_input());
}

#[test]
fn edits_focus_and_resize_clear_the_labels() {
    // An edit from another pane.
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 7);
    press(&mut ed, "g w");
    let doc = ed.view(v).unwrap().doc();
    let other = ed.open_view(doc).unwrap();
    let changes = crate::ChangeSet::from_edits(14, [(0..0, "X")]).unwrap();
    ed.commit(other, crate::Transaction::new(changes, None))
        .unwrap();
    assert!(ed.jump_labels().is_none(), "an edit");
    // A focus change.
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 7);
    press(&mut ed, "g w");
    let d2 = ed.open(Text::from("x"), None);
    ed.open_view(d2).unwrap();
    assert!(ed.jump_labels().is_none(), "a focus change");
    // A resize.
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 7);
    press(&mut ed, "g w");
    ed.handle(&Event::Resize {
        width: 60,
        height: 20,
    });
    assert!(ed.jump_labels().is_none(), "a resize");
    press(&mut ed, "a a");
    assert_ne!(selection(&ed, v), [(9, 11)], "the keys act as usual");
}

/// Review: a paste while labels wait edits the text, so the labels go;
/// the next key must act as usual, not be eaten by an invisible prompt.
#[test]
fn review_a_paste_does_not_leave_an_invisible_label_prompt() {
    let (mut ed, v) = editor("aa bb cc\nzz", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    ed.handle(&Event::Paste { text: "P".into() });
    assert!(ed.jump_labels().is_none());
    assert!(!ed.awaiting_input(), "the label prompt is dropped");
    press(&mut ed, "x");
    assert_eq!(selection(&ed, v), [(0, 10)], "x should select the line");
}

/// Review: a selection changed while labels wait (a click, a reply)
/// drops them; the old jump must not overwrite the new selection.
#[test]
fn review_external_selection_change_cancels_a_pending_jump() {
    let (mut ed, v) = editor("aa bb cc dd ee", 80, 24);
    at(&mut ed, v, 6, 7);
    press(&mut ed, "g w");
    at(&mut ed, v, 9, 10);
    assert!(ed.jump_labels().is_none(), "labels for the old cursor");
    press(&mut ed, "a");
    assert_ne!(selection(&ed, v), [(9, 11)], "the old jump is not taken");
    assert_eq!(
        ed.view(v).unwrap().mode(),
        ModeId::INSERT,
        "a acts as usual"
    );
}

/// Review: a first letter no label starts with ends the wait (Helix waits
/// for a second key when the prefix equals the count, with nothing drawn).
#[test]
fn review_jump_prefix_with_no_candidates_cancels() {
    let (mut ed, v) = editor(&"ab ".repeat(27), 200, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    assert_eq!(ed.jump_labels().unwrap().targets.len(), 26);
    press(&mut ed, "b");
    assert!(ed.jump_labels().is_none());
    assert!(!ed.awaiting_input(), "no label starts with b");
}

/// Review: words scrolled out of the view, sideways or below a wrapped
/// screen, get no labels (they could not be typed from what is shown).
#[test]
fn review_no_labels_for_horizontally_hidden_words() {
    let line = format!("hidden\n{}aa bb cc dd", " ".repeat(50));
    let (mut ed, v) = editor(&line, 20, 5);
    let bb = line.find("bb").unwrap();
    at(&mut ed, v, bb, bb + 1);
    press(&mut ed, "g w");
    let left = ed.view(v).unwrap().left();
    assert!(left > 0, "scrolled sideways");
    let t = targets(&ed, v);
    assert!(
        !t.is_empty() && !t.iter().any(|w| w == "hidden"),
        "invisible targets: {t:?}"
    );
    let line_start = line.find('\n').unwrap() + 1;
    for r in &ed.jump_labels().unwrap().targets {
        let column = r.start() - line_start;
        assert!(
            (left..left + 20).contains(&column),
            "{column} off screen: {t:?}"
        );
    }
    // Soft wrap: rows below the screen.
    let long = "aa bb cc dd ee ff gg hh ii jj kk ll mm";
    let (mut ed, v) = editor(long, 10, 3);
    ed.set_option(
        crate::Scope::Global,
        crate::OptionId::SOFT_WRAP,
        crate::OptionValue::Bool(true),
    )
    .unwrap();
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    let t = targets(&ed, v);
    // Two text rows of ten cells: `aa bb cc ` and `dd ee ff `.
    assert_eq!(t.len(), 5, "only the rows on screen: {t:?}");
    assert!(!t.iter().any(|w| w == "mm"), "{t:?}");
}

/// Review of `8fb3eda` (Medium): in a four-column pane, `x  ab` labelled
/// `ab` with its second letter off screen (a one-letter label cannot be
/// read as a pair). Both cells must be drawn.
#[test]
fn review_a_label_needs_both_letters_on_screen() {
    let (mut ed, v) = editor("x  ab", 4, 3);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    assert_eq!(ed.view(v).unwrap().left(), 0);
    assert!(ed.jump_labels().is_none(), "{:?}", ed.jump_labels());
    assert!(!ed.awaiting_input());
    // One column more: both letters fit.
    let (mut ed, v) = editor("x  ab", 5, 3);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    assert_eq!(targets(&ed, v), ["ab"]);
}

/// Review of `c084354` (Low): a zero-width word grapheme (U+1160) as a
/// word's second grapheme got the second letter, which no cell shows.
/// Both letters need a cell of their own.
#[test]
fn review_a_zero_width_grapheme_takes_no_letter() {
    let (mut ed, v) = editor("xx a\u{1160} bb\n", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    let starts: Vec<usize> = ed
        .jump_labels()
        .unwrap()
        .targets
        .iter()
        .map(|r| r.start())
        .collect();
    assert_eq!(starts, [8], "only bb");
}

/// Review of `c084354` (Low): labels stayed drawn behind a save-conflict
/// question, which owns the keys.
#[test]
fn review_labels_are_not_shown_under_a_question() {
    let (mut ed, v) = editor("xx aa bb\n", 80, 24);
    let doc = ed.view(v).unwrap().doc();
    at(&mut ed, v, 0, 1);
    press(&mut ed, "g w");
    assert!(ed.jump_labels().is_some());
    let node = ed.document(doc).unwrap().history().head();
    ed.saved_node(doc, "a".into(), node, Err(crate::file::SaveError::Conflict));
    assert_eq!(ed.input_mode(), ModeId::QUESTION);
    assert!(ed.jump_labels().is_none());
    // The question's key ends the label wait too.
    press(&mut ed, "n");
    assert!(!ed.awaiting_input());
}

/// Independent review of `879ec5b` (Medium): with wrap off, `g w` walked
/// every hidden word of each long line on screen (a 3 MB line: a second).
/// The scan now skips hidden stretches; it finds exactly the labels the
/// word-by-word scan finds.
mod skips {
    use super::*;
    use proptest::prelude::*;

    fn targets_with(s: &str, w: u16, h: u16, cursor: usize, wrap: bool, skips: bool) -> Vec<Range> {
        let (mut ed, v) = editor(s, w, h);
        if wrap {
            ed.set_option(Scope::Global, OptionId::SOFT_WRAP, OptionValue::Bool(true))
                .unwrap();
        }
        let r = Range::new(
            cursor,
            mode::next(ed.view_document(v).unwrap().1.text(), cursor),
        );
        ed.set_selection(v, Selection::single(r)).unwrap();
        ed.handle(&Event::Resize {
            width: w,
            height: h,
        });
        ed.start_jump_labels_with(v, false, skips);
        ed.labels
            .as_ref()
            .map(|l| l.targets.clone())
            .unwrap_or_default()
    }

    proptest! {
        #![proptest_config(ProptestConfig { cases: 2000, ..ProptestConfig::default() })]
        #[test]
        fn skipping_finds_the_same_labels(
            s in "[ab .,\\n\u{e9}\u{6f22}]{1,120}",
            w in 6u16..24,
            h in 3u16..8,
            c in any::<prop::sample::Index>(),
            wrap in any::<bool>(),
        ) {
            let text = Text::from(s.as_str());
            let mut bounds = vec![0];
            for g in text.graphemes(0, crate::Direction::Forward).unwrap() {
                bounds.push(bounds[bounds.len() - 1] + g.len());
            }
            bounds.pop();
            let cursor = bounds[c.index(bounds.len())];
            prop_assert_eq!(
                targets_with(&s, w, h, cursor, wrap, true),
                targets_with(&s, w, h, cursor, wrap, false)
            );
        }
    }

    #[test]
    fn a_long_line_on_screen_is_not_walked() {
        let s = format!("x\n{}\nyy zz\n", "ab ".repeat(1_000_000));
        let (mut ed, v) = editor(&s, 80, 24);
        at(&mut ed, v, 0, 1);
        let started = std::time::Instant::now();
        press(&mut ed, "g w");
        let took = started.elapsed();
        let t = targets(&ed, v);
        assert!(
            t.contains(&"yy".to_owned()) && t.contains(&"ab".to_owned()),
            "{t:?}"
        );
        assert!(t.len() < 60, "{}", t.len());
        // Walking the 3 MB line word by word takes seconds in a debug
        // build; skipping its hidden part, milliseconds.
        assert!(
            took < std::time::Duration::from_secs(1),
            "g w took {took:?}"
        );
    }
}

// Find labels (ADR-010): `f t F T`, labeled (helix-mode's), as flash.nvim's
// char mode.

fn bind_labeled_finds(ed: &mut Editor) {
    let owner = ed.new_owner("finds").unwrap();
    ed.bind_keys(
        owner,
        ModeId::NORMAL,
        &[
            ("f", "find-next-char-labeled"),
            ("t", "find-till-char-labeled"),
            ("F", "find-prev-char-labeled"),
            ("T", "till-prev-char-labeled"),
        ],
    )
    .unwrap();
}

fn find_editor(s: &str, w: u16, h: u16) -> (Editor, ViewId) {
    let (mut ed, v) = editor(s, w, h);
    bind_labeled_finds(&mut ed);
    (ed, v)
}

/// The labels' letters and the offsets they are drawn at.
fn find_cells(ed: &Editor, v: ViewId) -> Vec<(usize, char)> {
    let doc = ed.view_document(v).unwrap().1;
    ed.jump_labels().expect("labels shown").cells(doc.text())
}

#[test]
fn f_jumps_to_the_first_match_and_labels_the_rest() {
    //                 0123456789012345678
    let (mut ed, v) = find_editor("a.b.c.d\ne.f\n", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "f .");
    assert_eq!(selection(&ed, v), [(0, 2)], "f lands on the first `.`");
    assert_eq!(find_cells(&ed, v), [(3, 's'), (5, 'g'), (9, 'q')]);
    press(&mut ed, "g");
    assert_eq!(
        selection(&ed, v),
        [(0, 6)],
        "the label selects as `2 f .` would"
    );
    assert!(ed.jump_labels().is_none());
}

#[test]
fn t_and_backward_finds_label_their_matches() {
    //                              01234567
    let (mut ed, v) = find_editor("ab.c.d.e", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "t .");
    assert_eq!(selection(&ed, v), [(0, 2)]);
    assert_eq!(
        find_cells(&ed, v),
        [(4, 's'), (6, 'g')],
        "drawn on the char"
    );
    press(&mut ed, "g");
    assert_eq!(selection(&ed, v), [(0, 6)], "till: just before it");

    //                              01234567
    let (mut ed, v) = find_editor("a.b.c.de", 80, 24);
    at(&mut ed, v, 6, 7);
    press(&mut ed, "F .");
    assert_eq!(selection(&ed, v), [(7, 5)]);
    assert_eq!(find_cells(&ed, v), [(1, 'g'), (3, 's')], "nearest first");
    press(&mut ed, "g");
    assert_eq!(selection(&ed, v), [(7, 1)]);

    at(&mut ed, v, 7, 8);
    press(&mut ed, "T .");
    assert_eq!(selection(&ed, v), [(8, 6)]);
    press(&mut ed, "s");
    assert_eq!(selection(&ed, v), [(8, 4)], "till back: just after it");
}

#[test]
fn any_other_key_drops_the_labels_and_acts_as_usual() {
    let (mut ed, v) = find_editor("a.b.c.d", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "f .");
    press(&mut ed, "d");
    assert_eq!(text(&ed, v), "b.c.d", "`d` deleted what `f .` selected");
    assert!(ed.jump_labels().is_none());

    at(&mut ed, v, 0, 1);
    press(&mut ed, "f .");
    press(&mut ed, "esc");
    assert!(ed.jump_labels().is_none(), "esc drops them");
    assert_eq!(selection(&ed, v), [(0, 2)], "and keeps the jump");
    press(&mut ed, "s");
    assert_eq!(
        selection(&ed, v),
        [(0, 2)],
        "a letter after esc is no label"
    );
}

#[test]
fn one_match_or_none_needs_no_labels() {
    let (mut ed, v) = find_editor("a.b", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "f .");
    assert_eq!(selection(&ed, v), [(0, 2)]);
    assert!(ed.jump_labels().is_none());
    assert!(!ed.awaiting_input());
    press(&mut ed, "f z");
    assert_eq!(selection(&ed, v), [(0, 2)]);
    assert!(ed.jump_labels().is_none());
}

#[test]
fn only_matches_on_screen_get_labels() {
    // A short screen over many lines: labels only on the lines shown.
    let (mut ed, v) = find_editor(&"a.b\n".repeat(50), 80, 8);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "f .");
    let (view, doc) = ed.view_document(v).unwrap();
    let rows = usize::from(view.height);
    let cells = find_cells(&ed, v);
    assert!(
        !cells.is_empty() && cells.len() < rows,
        "{cells:?} on {rows} rows"
    );
    for (at, _) in cells {
        assert!(doc.text().line_of_offset(at).unwrap() < rows, "{at}");
    }
    // Without wrap, a match right of the edge is hidden.
    let wide = format!("a.b{}.\nc.d\n", " ".repeat(100));
    let (mut ed, v) = find_editor(&wide, 40, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "f .");
    assert_eq!(find_cells(&ed, v), [(wide.find("c.d").unwrap() + 1, 's')]);
}

#[test]
fn letters_run_out_after_the_alphabet() {
    let (mut ed, v) = find_editor(&".".repeat(60), 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "f .");
    assert_eq!(find_cells(&ed, v).len(), FIND_LABEL_ALPHABET.len());
    assert!(
        !FIND_LABEL_ALPHABET
            .iter()
            .any(|c| "hjkliardcyft".contains(*c))
    );
}

#[test]
fn the_plain_finds_show_no_labels() {
    let (mut ed, v) = editor("a.b.c.d", 80, 24);
    at(&mut ed, v, 0, 1);
    press(&mut ed, "f .");
    assert_eq!(selection(&ed, v), [(0, 2)]);
    assert!(ed.jump_labels().is_none());
}
