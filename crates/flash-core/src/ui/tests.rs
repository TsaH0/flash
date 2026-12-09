use std::collections::BTreeMap;

use compact_str::CompactString;
use proptest::prelude::*;

use super::layout::wrap_for_tests;
use super::*;
use crate::service::ServiceValue as V;

fn text(s: &str) -> UiNode {
    UiNode::Text {
        spans: vec![StatusSpan::plain(s)],
        wrap: false,
    }
}

fn list(id: &str, n: usize, selected: usize) -> UiNode {
    UiNode::List {
        id: id.into(),
        items: (0..n)
            .map(|i| ListItem {
                key: format!("k{i}").into(),
                spans: vec![StatusSpan::plain(format!("item {i}"))],
                action_id: None,
            })
            .collect(),
        selected,
        scroll: 0,
    }
}

fn rect(x: u16, y: u16, width: u16, height: u16) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Every operation, and the cursor, inside the layout's rectangle; every
/// text as wide as it says.
fn assert_inside(l: &UiLayout) {
    let r = l.rect;
    let (right, bottom) = (
        u32::from(r.x) + u32::from(r.width),
        u32::from(r.y) + u32::from(r.height),
    );
    let row = |x: u16, y: u16, w: u16| {
        assert!(
            x >= r.x && u32::from(x) + u32::from(w) <= right,
            "{x}+{w} outside {r:?}"
        );
        assert!(y >= r.y && u32::from(y) < bottom, "row {y} outside {r:?}");
    };
    for op in &l.ops {
        match op {
            DrawOp::Fill { rect: f, .. } => {
                assert!(f.width > 0 && f.height > 0);
                row(f.x, f.y, f.width);
                assert!(u32::from(f.y) + u32::from(f.height) <= bottom);
            }
            DrawOp::Text {
                x, y, width, text, ..
            } => {
                row(*x, *y, *width);
                assert!(*width > 0);
                let cells: u16 =
                    unicode_segmentation::UnicodeSegmentation::graphemes(text.as_str(), true)
                        .map(|g| {
                            crate::width::grapheme_width(g, 0, std::num::NonZeroU8::MIN).min(2)
                                as u16
                        })
                        .sum();
                assert!(cells <= *width, "{text:?} wider than {width}");
            }
            DrawOp::Repeat { x, y, width, .. } => {
                row(*x, *y, *width);
                assert!(*width > 0);
            }
        }
    }
    if let Some((x, y)) = l.cursor {
        row(x, y, 1);
    }
}

#[test]
fn a_column_stacks_fixed_rows_and_gives_the_rest_to_the_list() {
    let tree = UiNode::Column {
        gap: 0,
        children: vec![
            UiNode::Divider {
                title: Some("Files".into()),
            },
            list("files", 50, 0),
            UiNode::Badge {
                label: "3 errors".into(),
                scope: "diagnostic.error".into(),
            },
        ],
    };
    let l = layout(&tree, rect(10, 5, 30, 10), None);
    assert_inside(&l);
    // The divider on the first row, the badge on the last, the list's 8
    // rows between.
    let rows_of = |pred: &dyn Fn(&DrawOp) -> bool| -> Vec<u16> {
        l.ops
            .iter()
            .filter(|o| pred(o))
            .map(|o| match o {
                DrawOp::Text { y, .. } | DrawOp::Repeat { y, .. } => *y,
                DrawOp::Fill { rect, .. } => rect.y,
            })
            .collect()
    };
    let badge = rows_of(&|o| {
        matches!(
            o,
            DrawOp::Text {
                role: Role::Badge(_),
                ..
            }
        )
    });
    assert_eq!(badge, [14]);
    let items = rows_of(&|o| matches!(o, DrawOp::Text { text, .. } if text.starts_with("item")));
    assert_eq!(items, (6..14).collect::<Vec<_>>());
    assert!(matches!(&l.ops[0], DrawOp::Repeat { y: 5, .. }));
}

#[test]
fn a_list_scrolls_to_keep_its_selection_in_view() {
    let l = layout(&list("l", 100, 57), rect(0, 0, 20, 5), None);
    let shown: Vec<&str> = l
        .ops
        .iter()
        .filter_map(|o| match o {
            DrawOp::Text { text, .. } => Some(text.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(
        shown,
        ["item 53", "item 54", "item 55", "item 56", "item 57"]
    );
    assert!(
        l.ops
            .iter()
            .any(|o| matches!(o, DrawOp::Fill { rect, role: Role::Selected } if rect.y == 4))
    );
}

#[test]
fn a_row_shares_its_width_among_flexible_children_by_weight() {
    let tree = UiNode::Row {
        gap: 1,
        children: vec![
            text("ab"),
            UiNode::Spacer { flex: 1 },
            UiNode::Progress {
                fraction: 0.5,
                label: None,
            },
        ],
    };
    let l = layout(&tree, rect(0, 0, 23, 1), None);
    assert_inside(&l);
    // 23 - "ab" - 2 gaps = 19 shared: 10 for the spacer, 9 for the bar.
    let bar: Vec<_> = l
        .ops
        .iter()
        .filter(|o| matches!(o, DrawOp::Repeat { .. }))
        .collect();
    assert!(
        matches!(
            bar[0],
            DrawOp::Repeat {
                x: 14,
                width: 2,
                glyph: '█',
                ..
            }
        ),
        "{bar:?}"
    );
    assert!(
        l.ops
            .iter()
            .any(|o| matches!(o, DrawOp::Text { text, x: 19, .. } if text == " 50%"))
    );
}

#[test]
fn a_table_lays_its_columns_out_from_their_widest_cells() {
    let tree = UiNode::Table {
        id: "t".into(),
        headers: vec!["Name".into(), "Size".into()],
        rows: vec![
            TableRow {
                key: "a".into(),
                cells: vec!["alpha.rs".into(), "12".into()],
                action_id: None,
            },
            TableRow {
                key: "b".into(),
                cells: vec!["b".into(), "3400".into()],
                action_id: None,
            },
        ],
        selected: 1,
    };
    let l = layout(&tree, rect(0, 0, 40, 4), None);
    assert_inside(&l);
    let at = |s: &str| {
        l.ops.iter().find_map(|o| match o {
            DrawOp::Text { text, x, y, .. } if text == s => Some((*x, *y)),
            _ => None,
        })
    };
    assert_eq!(at("Name"), Some((0, 0)));
    assert_eq!(at("Size"), Some((10, 0)));
    assert_eq!(at("3400"), Some((10, 2)));
}

#[test]
fn the_focused_input_puts_the_cursor_after_its_text() {
    let tree = UiNode::Input {
        id: "q".into(),
        value: "hello".into(),
        placeholder: "search".into(),
        focused: true,
    };
    assert_eq!(
        layout(&tree, rect(4, 2, 20, 1), Some("q")).cursor,
        Some((9, 2))
    );
    assert_eq!(layout(&tree, rect(4, 2, 20, 1), None).cursor, None);
    // Longer than the line: its end shows, the cursor on the last cell.
    let l = layout(&tree, rect(0, 0, 4, 1), Some("q"));
    assert_inside(&l);
    assert_eq!(l.cursor, Some((3, 0)));
    assert!(
        l.ops
            .iter()
            .any(|o| matches!(o, DrawOp::Text { text, .. } if text == "llo"))
    );
}

#[test]
fn wrapped_text_breaks_after_spaces() {
    let spans = [StatusSpan::plain("the quick brown fox")];
    assert_eq!(wrap_for_tests(&spans, 10), ["the quick ", "brown fox"]);
    assert_eq!(
        wrap_for_tests(&spans, 3),
        ["the", " ", "qui", "ck ", "bro", "wn ", "fox"]
    );
}

#[test]
fn a_tree_parses_from_a_service_value() {
    fn map(pairs: &[(&str, V)]) -> V {
        V::Map(
            pairs
                .iter()
                .map(|(k, v)| (CompactString::from(*k), v.clone()))
                .collect::<BTreeMap<_, _>>(),
        )
    }
    let tree = map(&[
        ("type", V::str("column")),
        (
            "children",
            V::List(vec![
                map(&[("type", V::str("divider")), ("title", V::str("Hi"))]),
                map(&[
                    ("type", V::str("list")),
                    ("id", V::str("l")),
                    (
                        "items",
                        V::List(vec![
                            V::str("one"),
                            map(&[
                                ("key", V::str("2")),
                                (
                                    "spans",
                                    V::List(vec![map(&[
                                        ("text", V::str("two")),
                                        ("fg", V::str("#ff0000")),
                                        ("bold", V::Bool(true)),
                                    ])]),
                                ),
                                ("action", V::str("open")),
                            ]),
                        ]),
                    ),
                    ("selected", V::Int(1)),
                ]),
                map(&[("type", V::str("progress")), ("fraction", V::Float(0.25))]),
            ]),
        ),
    ]);
    let node = UiNode::from_value(&tree).unwrap();
    let UiNode::Column { children, .. } = &node else {
        panic!("{node:?}");
    };
    assert_eq!(children.len(), 3);
    let UiNode::List {
        items, selected, ..
    } = &children[1]
    else {
        panic!();
    };
    assert_eq!(*selected, 1);
    assert_eq!(items[0].key, "one");
    assert_eq!(items[1].action_id.as_deref(), Some("open"));
    assert_eq!(
        items[1].spans[0].fg,
        Some(ColorSpec::Rgb { r: 255, g: 0, b: 0 })
    );
    assert!(items[1].spans[0].bold);
    // Mistakes are named.
    let bad = map(&[("type", V::str("list"))]);
    assert_eq!(
        UiNode::from_value(&bad),
        Err(UiError::Invalid("a list needs an `id`".into()))
    );
    let bad = map(&[("type", V::str("blink"))]);
    assert!(matches!(UiNode::from_value(&bad), Err(UiError::Invalid(_))));
}

#[test]
fn depth_and_size_are_bounded() {
    let mut deep = text("x");
    for _ in 0..MAX_UI_DEPTH - 1 {
        deep = UiNode::Column {
            gap: 0,
            children: vec![deep],
        };
    }
    assert_eq!(deep.validate(), Ok(()));
    let deeper = UiNode::Row {
        gap: 0,
        children: vec![deep],
    };
    assert_eq!(deeper.validate(), Err(UiError::TooDeep));
    assert_eq!(list("l", MAX_UI_NODES - 1, 0).validate(), Ok(()));
    assert_eq!(list("l", MAX_UI_NODES, 0).validate(), Err(UiError::TooMany));
    let wide = UiNode::Row {
        gap: 0,
        children: vec![text("x"); MAX_UI_NODES],
    };
    assert_eq!(wide.validate(), Err(UiError::TooMany));
    let long = UiNode::Text {
        spans: vec![StatusSpan::plain("x"); MAX_UI_SPANS + 1],
        wrap: false,
    };
    assert_eq!(long.validate(), Err(UiError::TooLong));
    // Parsing stops early: a list of a million items is refused before
    // its items are read.
    let mut m = BTreeMap::new();
    m.insert(CompactString::from("type"), V::str("list"));
    m.insert(CompactString::from("id"), V::str("l"));
    m.insert(
        CompactString::from("items"),
        V::List(vec![V::Null; 1_000_000]),
    );
    assert_eq!(UiNode::from_value(&V::Map(m)), Err(UiError::TooMany));
}

#[test]
fn a_surface_lays_out_again_only_when_its_rect_or_revision_changes() {
    let mut s = UiSurface::new(crate::editor::Owner::BUILTIN, list("l", 10, 0));
    assert_eq!(s.focused_widget.as_deref(), Some("l"));
    let r = rect(0, 0, 20, 5);
    assert!(s.cached(r).is_none());
    let first = s.layout(r).clone();
    assert_eq!(s.cached(r), Some(&first));
    assert!(s.cached(rect(0, 0, 21, 5)).is_none());
    s.set_tree(list("l", 10, 3));
    assert!(s.cached(r).is_none());
    assert_ne!(s.layout(r), &first);
    // The focus stays on a widget the new tree still has.
    assert_eq!(s.focused_widget.as_deref(), Some("l"));
    s.set_tree(text("gone"));
    assert_eq!(s.focused_widget, None);
}

/// Any tree: containers nested a few levels around every widget, odd
/// text included.
fn node() -> impl Strategy<Value = UiNode> {
    let words = prop_oneof![
        Just(String::new()),
        "[a-z ]{0,12}",
        Just("老虎 😀 e\u{301} \t x\n y".to_owned()),
        Just("a".repeat(300)),
    ];
    let span = (words.clone(), any::<bool>()).prop_map(|(t, bold)| StatusSpan {
        bold,
        ..StatusSpan::plain(t)
    });
    let leaf = prop_oneof![
        (prop::collection::vec(span.clone(), 0..4), any::<bool>())
            .prop_map(|(spans, wrap)| UiNode::Text { spans, wrap }),
        (
            prop::collection::vec(prop::collection::vec(span.clone(), 0..3), 0..40),
            any::<usize>(),
            any::<usize>()
        )
            .prop_map(|(items, selected, scroll)| UiNode::List {
                id: "l".into(),
                items: items
                    .into_iter()
                    .map(|spans| ListItem {
                        key: "k".into(),
                        spans,
                        action_id: None,
                    })
                    .collect(),
                selected,
                scroll,
            }),
        (
            prop::collection::vec(words.clone(), 0..4),
            prop::collection::vec(prop::collection::vec(words.clone(), 0..5), 0..20),
            any::<usize>()
        )
            .prop_map(|(headers, rows, selected)| UiNode::Table {
                id: "t".into(),
                headers: headers.into_iter().map(Into::into).collect(),
                rows: rows
                    .into_iter()
                    .map(|cells| TableRow {
                        key: "k".into(),
                        cells: cells.into_iter().map(Into::into).collect(),
                        action_id: None,
                    })
                    .collect(),
                selected,
            }),
        (words.clone(), words.clone()).prop_map(|(label, scope)| UiNode::Badge {
            label: label.into(),
            scope: scope.into(),
        }),
        prop::option::of(words.clone()).prop_map(|t| UiNode::Divider {
            title: t.map(Into::into)
        }),
        (
            prop_oneof![
                any::<f32>(),
                Just(f32::NAN),
                Just(f32::INFINITY),
                0.0f32..1.0
            ],
            prop::option::of(words.clone())
        )
            .prop_map(|(fraction, label)| UiNode::Progress {
                fraction,
                label: label.map(Into::into),
            }),
        (words.clone(), words.clone(), any::<bool>()).prop_map(|(value, placeholder, focused)| {
            UiNode::Input {
                id: "i".into(),
                value,
                placeholder: placeholder.into(),
                focused,
            }
        }),
        any::<u16>().prop_map(|flex| UiNode::Spacer { flex }),
    ];
    leaf.prop_recursive(5, 64, 6, |inner| {
        prop_oneof![
            (any::<u16>(), prop::collection::vec(inner.clone(), 0..6)).prop_map(
                |(gap, children)| UiNode::Row {
                    gap: gap % 4,
                    children
                }
            ),
            (
                prop_oneof![0u16..3, Just(u16::MAX)],
                prop::collection::vec(inner, 0..6)
            )
                .prop_map(|(gap, children)| UiNode::Column { gap, children }),
        ]
    })
}

fn any_rect() -> impl Strategy<Value = Rect> {
    prop_oneof![
        Just(rect(0, 0, 0, 0)),
        Just(rect(0, 0, 1, 1)),
        Just(rect(5, 5, 1, 0)),
        Just(rect(u16::MAX - 1, u16::MAX - 1, u16::MAX, u16::MAX)),
        (0u16..300, 0u16..100, 0u16..300, 0u16..100).prop_map(|(x, y, w, h)| rect(x, y, w, h)),
    ]
}

/// Builds a surface for `owner` per tree, and checks none outlives its
/// owner's teardown.
#[derive(Debug, Clone)]
enum Step {
    Open(u8),
    Close(usize),
    Remove(u8),
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(256))]

    #[test]
    fn layout_never_panics_and_stays_inside(tree in node(), r in any_rect(), focus in any::<bool>()) {
        let l = layout(&tree, r, focus.then_some("i"));
        assert_inside(&l);
        prop_assert!(l.rect.width <= r.width && l.rect.height <= r.height);
        // Laid out again, the same.
        prop_assert_eq!(&layout(&tree, r, focus.then_some("i")), &l);
    }

    #[test]
    fn validation_enforces_depth_and_count(tree in node(), wrap_in in 0usize..40) {
        let mut t = tree;
        let mut depth = 1usize;
        let mut walk = vec![(&t, 1usize)];
        let mut count = 0usize;
        while let Some((n, d)) = walk.pop() {
            depth = depth.max(d);
            count += 1 + match n {
                UiNode::List { items, .. } => items.len(),
                UiNode::Table { rows, .. } => rows.len(),
                _ => 0,
            };
            walk.extend(n.children().iter().map(|c| (c, d + 1)));
        }
        for _ in 0..wrap_in {
            t = UiNode::Column { gap: 0, children: vec![t] };
        }
        let depth = depth + wrap_in;
        let count = count + wrap_in;
        let ok = t.validate();
        if depth > MAX_UI_DEPTH {
            prop_assert_eq!(ok, Err(UiError::TooDeep));
        } else if count > MAX_UI_NODES {
            prop_assert_eq!(ok, Err(UiError::TooMany));
        } else {
            prop_assert_eq!(ok, Ok(()));
        }
    }

    #[test]
    fn owner_teardown_leaves_no_surface(steps in prop::collection::vec(
        prop_oneof![
            (0u8..3).prop_map(Step::Open),
            any::<usize>().prop_map(Step::Close),
            (0u8..3).prop_map(Step::Remove),
        ],
        1..40,
    )) {
        let mut ed = crate::Editor::new_minimal(80, 24);
        let owners: Vec<_> = (0..3)
            .map(|i| ed.new_owner(&format!("p{i}")).unwrap())
            .collect();
        let mut live = [true; 3];
        let mut open: Vec<(usize, crate::PanelId)> = Vec::new();
        for step in steps {
            match step {
                Step::Open(i) => {
                    let i = usize::from(i);
                    let spec = crate::SurfaceSpec::float("t");
                    match ed.open_surface(owners[i], spec, list("l", 5, 0), true) {
                        Ok(id) => {
                            prop_assert!(live[i]);
                            open.push((i, id));
                        }
                        Err(_) => prop_assert!(!live[i]),
                    }
                }
                Step::Close(k) if !open.is_empty() => {
                    let (i, id) = open.remove(k % open.len());
                    prop_assert!(ed.close_surface(owners[i], id).is_ok());
                }
                Step::Close(_) => {}
                Step::Remove(i) => {
                    let i = usize::from(i);
                    if live[i] {
                        ed.remove_owner(owners[i]);
                        live[i] = false;
                        open.retain(|(o, _)| *o != i);
                    }
                }
            }
            prop_assert_eq!(ed.surfaces().count(), open.len());
            for (i, id) in &open {
                prop_assert_eq!(ed.surface(*id).map(|s| s.owner), Some(owners[*i]));
            }
            if let Some(f) = ed.focused_surface() {
                prop_assert!(open.iter().any(|(_, id)| *id == f));
            }
        }
    }
}
