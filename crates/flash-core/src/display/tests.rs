use super::*;
use crate::editor::Owner;
use crate::{ChangeSet, Text};

const OWNER: Owner = Owner::CONFIG;

fn text(s: &str) -> Text {
    Text::from(s)
}

/// Lines `l0\n` … `l{n-1}\n`.
fn lines(n: usize) -> String {
    (0..n).map(|i| format!("l{i}\n")).collect()
}

fn st(s: &str) -> StyledText {
    StyledText::new(s, None)
}

fn apply(layers: &mut DisplayLayers, t: &mut Text, edits: &[(std::ops::Range<usize>, &str)]) {
    let changes = ChangeSet::from_edits(t.byte_len(), edits.iter().cloned()).unwrap();
    changes.apply(t).unwrap();
    layers.map(&changes);
    layers.settle(t);
}

#[test]
fn virtual_text_is_cut_and_cleaned() {
    assert_eq!(StyledText::new("a\tb\nc", None).text, "a b c");
    let long = "é".repeat(400);
    let cut = StyledText::new(&long, None).text;
    assert!(cut.len() <= MAX_VIRTUAL_TEXT && long.starts_with(cut.as_str()));
    assert_eq!(text_width("日本"), 4);
}

#[test]
fn a_collapsed_fold_hides_the_lines_after_its_first() {
    let t = text(&lines(10));
    let mut d = DisplayLayers::default();
    // From inside line 2 to inside line 5.
    let id = d.add_fold(&t, OWNER, 7..16, None, true).unwrap();
    let l = d.lines();
    assert!(!l.is_hidden(2));
    assert!((3..=5).all(|i| l.is_hidden(i)));
    assert!(!l.is_hidden(6));
    assert_eq!(l.fold_head(2).map(|(f, _)| f), Some(id));
    assert_eq!(l.shown_at_or_after(3, 10), Some(6));
    assert_eq!(l.shown_at_or_before(5), 2);
    assert_eq!(l.step_shown(1, 2, true, 10), 6);
    assert_eq!(l.step_shown(6, 1, false, 10), 2);
    // Opened: nothing hidden; a fold on one line hides nothing.
    assert!(d.set_collapsed(&t, id, false));
    assert!(d.lines().is_plain());
    d.add_fold(&t, OWNER, 0..1, None, true).unwrap();
    assert!(d.lines().is_plain());
}

#[test]
fn nested_and_overlapping_folds_merge_their_hidden_runs() {
    let t = text(&lines(20));
    let mut d = DisplayLayers::default();
    let line = |n: usize| t.line_start(n).unwrap();
    // Lines 2..=8, 4..=5 and 8..=11 (an end at a line's start holds
    // none of that line).
    d.add_fold(&t, OWNER, line(2)..line(8) + 1, None, true)
        .unwrap();
    d.add_fold(&t, OWNER, line(4)..line(6), None, true).unwrap();
    d.add_fold(&t, OWNER, line(8)..line(12), None, true)
        .unwrap();
    assert_eq!(d.lines().hidden(), &[(3, 11)]);
    // The inner fold's head is hidden: not drawn.
    assert!(d.lines().fold_head(4).is_none());
    assert!(d.lines().fold_head(2).is_some());
    // Line 8 heads a fold but is hidden by the first one.
    assert!(d.lines().fold_head(8).is_none());
}

#[test]
fn reveal_opens_only_the_folds_hiding_the_line() {
    let t = text(&lines(20));
    let line = |n: usize| t.line_start(n).unwrap();
    let mut d = DisplayLayers::default();
    let outer = d
        .add_fold(&t, OWNER, line(2)..line(10), None, true)
        .unwrap();
    let other = d
        .add_fold(&t, OWNER, line(12)..line(15), None, true)
        .unwrap();
    assert!(d.reveal_line(&t, 5));
    assert!(!d.fold(outer).unwrap().collapsed);
    assert!(d.fold(other).unwrap().collapsed);
    assert!(!d.reveal_line(&t, 5));
}

#[test]
fn folds_follow_edits_and_go_when_their_text_does() {
    let mut t = text(&lines(10));
    let mut d = DisplayLayers::default();
    let line = |t: &Text, n: usize| t.line_start(n).unwrap();
    let a = line(&t, 4);
    let b = line(&t, 7);
    // Lines 4..=6: the end, line 7's start, holds none of line 7.
    let id = d.add_fold(&t, OWNER, a..b, None, true).unwrap();
    assert_eq!(d.lines().hidden(), &[(5, 6)]);
    // Two lines inserted at the top: the fold moves down two lines.
    apply(&mut d, &mut t, &[(0..0, "x\ny\n")]);
    assert_eq!(d.lines().hidden(), &[(7, 8)]);
    // Its whole text deleted: it goes.
    let (a, b) = (line(&t, 6), line(&t, 9));
    apply(&mut d, &mut t, &[(a..b, "")]);
    assert!(d.fold(id).is_none());
    assert!(d.lines().is_plain());
}

#[test]
fn blocks_add_rows_to_their_line_and_follow_it() {
    let mut t = text(&lines(10));
    let mut d = DisplayLayers::default();
    let row = vec![st("hello")];
    let at = t.line_start(3).unwrap() + 1;
    let above = d
        .add_block(
            &t,
            OWNER,
            at,
            BlockPlacement::Above,
            vec![row.clone(), row.clone()],
        )
        .unwrap();
    d.add_block(&t, OWNER, at, BlockPlacement::Below, vec![row.clone()])
        .unwrap();
    assert_eq!(d.block(above).unwrap().anchor, t.line_start(3).unwrap());
    assert_eq!(d.lines().block_rows(3), (2, 1));
    assert_eq!(d.lines().blocks_of(3).count(), 2);
    assert_eq!(
        d.lines().blocks_of(3).next().unwrap().0,
        BlockPlacement::Above
    );
    apply(&mut d, &mut t, &[(0..0, "new\n")]);
    assert_eq!(d.lines().block_rows(3), (0, 0));
    assert_eq!(d.lines().block_rows(4), (2, 1));
    // Typing at its line's start keeps the block on that line.
    let s = t.line_start(4).unwrap();
    apply(&mut d, &mut t, &[(s..s, "zz")]);
    assert_eq!(d.lines().block_rows(4), (2, 1));
    // A block on a hidden line is hidden with it.
    let a = t.line_start(2).unwrap();
    let b = t.line_start(6).unwrap();
    d.add_fold(&t, OWNER, a..b, None, true).unwrap();
    assert_eq!(d.lines().block_rows(4), (0, 0));
    assert!(matches!(
        d.add_block(&t, OWNER, 0, BlockPlacement::Above, vec![]),
        Err(DisplayError::BlockRows(0))
    ));
}

#[test]
fn inlays_stay_sorted_and_move_by_their_kind() {
    let mut t = text("let x = f(a);\n");
    let mut d = DisplayLayers::default();
    // A type after `x`, a parameter name before `a`.
    d.set_inlays(
        &t,
        OWNER,
        vec![
            (10, InlayKind::Parameter, st("arg: ")),
            (5, InlayKind::Type, st(": i32")),
        ],
    )
    .unwrap();
    assert_eq!(
        d.inlays().iter().map(|i| i.offset).collect::<Vec<_>>(),
        [5, 10]
    );
    assert_eq!(d.inlays()[0].width, 5);
    // Typed right at each: the type stays before, the parameter moves.
    apply(&mut d, &mut t, &[(5..5, "y"), (10..10, "b")]);
    assert_eq!(
        d.inlays().iter().map(|i| i.offset).collect::<Vec<_>>(),
        [5, 12]
    );
    assert_eq!(d.inlays_in(0..6).len(), 1);
    // Replaced wholesale by the same owner; another owner's stay.
    d.set_inlays(&t, Owner::DEFAULTS, vec![(0, InlayKind::Custom, st("!"))])
        .unwrap();
    d.set_inlays(&t, OWNER, vec![]).unwrap();
    assert_eq!(d.inlays().len(), 1);
    assert!(matches!(
        d.set_inlays(&t, OWNER, vec![(999, InlayKind::Type, st("x"))]),
        Err(DisplayError::InvalidOffset(999))
    ));
}

#[test]
fn an_owner_takes_everything_it_added_with_it() {
    let t = text(&lines(10));
    let mut d = DisplayLayers::default();
    d.add_fold(&t, OWNER, 3..12, None, true).unwrap();
    d.add_block(&t, OWNER, 0, BlockPlacement::Below, vec![vec![st("b")]])
        .unwrap();
    d.set_inlays(&t, OWNER, vec![(1, InlayKind::Type, st("t"))])
        .unwrap();
    d.add_fold(&t, Owner::DEFAULTS, 0..9, None, false).unwrap();
    let epoch = d.epoch();
    assert_eq!(d.remove_owner(&t, OWNER), 3);
    assert!(d.epoch() > epoch);
    assert_eq!(d.folds().len(), 1);
    assert!(d.inlays().is_empty() && d.blocks().is_empty());
    assert!(d.lines().is_plain());
    assert_eq!(d.clear_owner(&t, Owner::DEFAULTS, DisplayKind::Folds), 1);
    assert!(d.is_empty());
}

#[test]
fn a_row_cut_after_an_inlay_does_not_count_it_twice() {
    use crate::Document;
    use crate::layout::{Layout, LayoutConfig};
    use std::num::{NonZeroU8, NonZeroUsize};
    // Width 5, tab 4: `abcd` and the one-cell inlay at 4 fill row 0; the
    // tab does not fit. Row 1 starts at column 4 with the inlay: the tab
    // runs from column 5 to 8, so `x` is drawn four cells in. (Row 1 is
    // full: the line end's cell opens row 2.)
    let mut doc = Document::new(Text::from("abcd\tx"), None);
    let (layers, t) = doc.display_mut();
    layers
        .set_inlays(t, OWNER, vec![(4, InlayKind::Custom, st("!"))])
        .unwrap();
    let mut layout = Layout::new(LayoutConfig {
        tab_width: NonZeroU8::new(4).unwrap(),
        wrap: NonZeroUsize::new(5),
    });
    layout.sync(&doc);
    let rows: Vec<_> = layout
        .rows(&doc, 0, 0)
        .map(|r| (r.start, r.column))
        .collect();
    assert_eq!(rows, [(0, 0), (4, 4), (6, 9)]);
    let p = layout.to_display(doc.text(), 5).unwrap();
    assert_eq!((p.row, p.column), (1, 4));
}
