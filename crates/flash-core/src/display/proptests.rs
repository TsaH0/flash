//! The display mapping under random texts, inlays, folds, blocks and wrap
//! widths (ADR-015): buffer → display is monotone, display → buffer lands
//! on a char boundary, and a shown grapheme maps back to itself.

use std::num::{NonZeroU8, NonZeroUsize};

use proptest::prelude::*;

use super::*;
use crate::editor::Owner;
use crate::layout::{Layout, LayoutConfig};
use crate::strategies::{floor_boundary, text_strategy};
use crate::{Document, Text};

#[derive(Debug, Clone)]
struct Scene {
    text: String,
    inlays: Vec<(usize, String)>,
    folds: Vec<(usize, usize, bool)>,
    blocks: Vec<(usize, bool, usize)>,
    wrap: Option<usize>,
    tab: u8,
}

fn scene() -> impl Strategy<Value = Scene> {
    (
        text_strategy(40),
        prop::collection::vec((any::<usize>(), "[a-z: ]{0,6}"), 0..6),
        prop::collection::vec((any::<usize>(), any::<usize>(), any::<bool>()), 0..4),
        prop::collection::vec((any::<usize>(), any::<bool>(), 1usize..4), 0..4),
        prop_oneof![Just(None), (1usize..12).prop_map(Some)],
        1u8..5,
    )
        .prop_map(|(text, inlays, folds, blocks, wrap, tab)| Scene {
            inlays: inlays
                .into_iter()
                .map(|(o, s)| (floor_boundary(&text, o % (text.len() + 1)), s))
                .collect(),
            folds: folds
                .into_iter()
                .map(|(a, b, c)| {
                    let a = floor_boundary(&text, a % (text.len() + 1));
                    let b = floor_boundary(&text, b % (text.len() + 1));
                    (a.min(b), a.max(b), c)
                })
                .collect(),
            blocks: blocks
                .into_iter()
                .map(|(o, above, n)| (floor_boundary(&text, o % (text.len() + 1)), above, n))
                .collect(),
            text,
            wrap,
            tab,
        })
}

fn build(s: &Scene) -> (Document, Layout) {
    let mut doc = Document::new(Text::from(s.text.as_str()), None);
    let (layers, text) = doc.display_mut();
    let owner = Owner::CONFIG;
    layers
        .set_inlays(
            text,
            owner,
            s.inlays
                .iter()
                .map(|(o, t)| (*o, InlayKind::Type, StyledText::new(t, None)))
                .collect(),
        )
        .unwrap();
    for &(a, b, collapsed) in &s.folds {
        layers.add_fold(text, owner, a..b, None, collapsed).unwrap();
    }
    for &(o, above, n) in &s.blocks {
        let placement = if above {
            BlockPlacement::Above
        } else {
            BlockPlacement::Below
        };
        let lines = vec![vec![StyledText::new("block", None)]; n];
        layers.add_block(text, owner, o, placement, lines).unwrap();
    }
    let mut layout = Layout::new(LayoutConfig {
        tab_width: NonZeroU8::new(s.tab).unwrap(),
        wrap: s.wrap.and_then(NonZeroUsize::new),
    });
    layout.sync(&doc);
    (doc, layout)
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn buffer_to_display_is_monotone(s in scene()) {
        let (doc, mut layout) = build(&s);
        let text = doc.text();
        let mut last: Option<DisplayPoint> = None;
        for o in 0..=text.byte_len() {
            if text.check_offset(o).is_err() {
                continue;
            }
            let p = layout.to_display(text, o).unwrap();
            if let Some(prev) = last {
                prop_assert!(prev <= p, "offset {}: {:?} after {:?}", o, p, prev);
            }
            prop_assert!(!layout.display().is_hidden(p.line));
            last = Some(p);
        }
    }

    #[test]
    fn display_to_buffer_lands_on_a_char_boundary(
        s in scene(),
        points in prop::collection::vec((0usize..40, 0usize..8, 0usize..30), 1..20),
    ) {
        let (doc, mut layout) = build(&s);
        let text = doc.text();
        for (line, row, column) in points {
            let o = layout.to_buffer(text, DisplayPoint { line, row, column });
            prop_assert!(o <= text.byte_len());
            prop_assert!(text.check_offset(o).is_ok(), "{} is not a char boundary", o);
        }
    }

    #[test]
    fn a_shown_grapheme_maps_back_to_itself(s in scene()) {
        let (doc, mut layout) = build(&s);
        let text = doc.text();
        let mut pos = 0;
        let graphemes: Vec<String> = text
            .graphemes(0, crate::Direction::Forward)
            .unwrap()
            .map(|g| g.to_string())
            .collect();
        for g in graphemes {
            let line = text.line_of_offset(pos).unwrap();
            let width = crate::width::grapheme_width(&g, 0, NonZeroU8::MIN);
            if !layout.display().is_hidden(line) && width > 0 && g != "\t" && !g.contains('\n') {
                let p = layout.to_display(text, pos).unwrap();
                prop_assert_eq!(layout.to_buffer(text, p), pos, "grapheme {:?} at {}", g, pos);
            }
            pos += g.len();
        }
    }

    #[test]
    fn edits_never_break_the_layers(
        s in scene(),
        edits in prop::collection::vec((any::<usize>(), any::<usize>(), "[a\n ]{0,3}"), 1..8),
    ) {
        let (doc, _) = build(&s);
        let mut text = doc.text().clone();
        let mut layers = doc.display().clone();
        for (a, b, insert) in edits {
            let t = text.to_string();
            let a = floor_boundary(&t, a % (t.len() + 1));
            let b = floor_boundary(&t, b % (t.len() + 1));
            let (a, b) = (a.min(b), a.max(b));
            let changes = crate::ChangeSet::from_edits(t.len(), [(a..b, insert.as_str())]).unwrap();
            changes.apply(&mut text).unwrap();
            layers.map(&changes);
            layers.settle(&text);
            for i in layers.inlays() {
                prop_assert!(text.check_offset(i.offset).is_ok());
            }
            prop_assert!(layers.inlays().is_sorted_by_key(|i| i.offset));
            for f in layers.folds() {
                prop_assert!(f.range.start <= f.range.end);
                prop_assert!(text.check_offset(f.range.end).is_ok());
            }
            for b in layers.blocks() {
                let line = text.line_of_offset(b.anchor).unwrap();
                prop_assert_eq!(text.line_start(line).unwrap(), b.anchor);
            }
            let lines = layers.lines();
            // Line 0 always shows; every hidden run is inside the text.
            prop_assert!(!lines.is_hidden(0));
            for &(_, end) in lines.hidden() {
                prop_assert!(end < text.line_count());
            }
        }
    }
}
